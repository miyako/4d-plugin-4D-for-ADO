/*
 * 4D plugin layer for the 4D for ADO replacement ("DBGateway" commands).
 *
 * This file only marshals 4D values. All behaviour (handles, error state,
 * parameters, conversions, gateway protocol, TLS) lives in the Rust client
 * library behind dbgw_client.h.
 *
 * Execution model: every command is declared threadSafe:false. Commands that
 * may wait on the network run their library call on a per-process worker
 * thread while the calling 4D process sleeps in short slices, so other 4D
 * processes keep running. The worker thread never calls the 4D SDK.
 */

#include "DBGateway-4dplugin.h"

#include <chrono>
#include <condition_variable>
#include <cstring>
#include <functional>
#include <map>
#include <memory>
#include <mutex>
#include <thread>
#include <vector>

#if defined(__APPLE__)
#include <dlfcn.h>
#elif defined(_WIN32)
#include <windows.h>
#endif

namespace {

static_assert(sizeof(PA_Unichar) == sizeof(uint16_t), "PA_Unichar must be UTF-16");

/* ------------------------------------------------------------------ */
/* Per-process worker thread                                            */

class Worker {
public:
    Worker() : thread_([this] { loop(); }) {}

    ~Worker() {
        {
            std::lock_guard<std::mutex> g(m_);
            stop_ = true;
        }
        cv_.notify_all();
        if (thread_.joinable()) thread_.join();
    }

    Worker(const Worker &) = delete;
    Worker &operator=(const Worker &) = delete;

    /* Run job on the worker; the calling 4D process yields while waiting. */
    void run(const std::function<void()> &job, PA_long32 process) {
        std::unique_lock<std::mutex> g(m_);
        job_ = &job;
        done_ = false;
        cv_.notify_all();
        /* Fast path: most requests complete within a few milliseconds. */
        if (done_cv_.wait_for(g, std::chrono::milliseconds(3), [this] { return done_; })) return;
        while (!done_) {
            g.unlock();
            PA_PutProcessToSleep(process, 1); /* one tick */
            g.lock();
        }
    }

private:
    void loop() {
        std::unique_lock<std::mutex> g(m_);
        for (;;) {
            cv_.wait(g, [this] { return stop_ || job_ != nullptr; });
            if (stop_) return;
            const std::function<void()> *job = job_;
            g.unlock();
            (*job)();
            g.lock();
            job_ = nullptr;
            done_ = true;
            done_cv_.notify_all();
        }
    }

    std::mutex m_;
    std::condition_variable cv_;
    std::condition_variable done_cv_;
    const std::function<void()> *job_ = nullptr;
    bool done_ = true;
    bool stop_ = false;
    std::thread thread_;
};

std::mutex gWorkersMutex;
std::map<PA_long32, std::unique_ptr<Worker>> gWorkers;

Worker *worker_for(PA_long32 process) {
    std::lock_guard<std::mutex> g(gWorkersMutex);
    auto it = gWorkers.find(process);
    if (it != gWorkers.end()) return it->second.get();
    try {
        auto w = std::make_unique<Worker>();
        Worker *p = w.get();
        gWorkers[process] = std::move(w);
        return p;
    } catch (...) {
        return nullptr; /* thread creation failed: run inline */
    }
}

void drop_worker(PA_long32 process) {
    std::unique_ptr<Worker> w;
    {
        std::lock_guard<std::mutex> g(gWorkersMutex);
        auto it = gWorkers.find(process);
        if (it == gWorkers.end()) return;
        w = std::move(it->second);
        gWorkers.erase(it);
    }
    /* joined outside the lock */
}

void drop_all_workers() {
    std::map<PA_long32, std::unique_ptr<Worker>> all;
    {
        std::lock_guard<std::mutex> g(gWorkersMutex);
        all.swap(gWorkers);
    }
}

/* Run a library call that may block on the network. */
void blocking(PA_long32 process, const std::function<void()> &job) {
    Worker *w = worker_for(process);
    if (w)
        w->run(job, process);
    else
        job();
}

/* ------------------------------------------------------------------ */
/* Marshaling helpers                                                   */

struct TextArg {
    const uint16_t *ptr;
    size_t len;
};

TextArg text_param(PA_PluginParameters params, short index) {
    PA_Unistring *u = PA_GetStringParameter(params, index);
    if (!u) return {nullptr, 0};
    PA_long32 len = PA_GetUnistringLength(u);
    return {reinterpret_cast<const uint16_t *>(PA_GetUnistring(u)), len > 0 ? (size_t)len : 0};
}

/* Copy a library string into a NUL-terminated PA_Unichar buffer. */
std::vector<PA_Unichar> to_unichars(const DbgwU16 &s) {
    std::vector<PA_Unichar> v(s.len + 1, 0);
    for (size_t i = 0; i < s.len; ++i) v[i] = (PA_Unichar)s.ptr[i];
    return v;
}

/* Write text into a Text variable passed by reference. */
void set_text_param(PA_PluginParameters params, short index, DbgwU16 s) {
    std::vector<PA_Unichar> buf = to_unichars(s);
    dbgw_free_u16(s);
    PA_Unistring *u = PA_GetStringParameter(params, index);
    if (u) PA_SetUnistring(u, buf.data());
}

void return_text(PA_PluginParameters params, DbgwU16 s) {
    std::vector<PA_Unichar> buf = to_unichars(s);
    dbgw_free_u16(s);
    PA_ReturnString(params, buf.data());
}

/* Owns a staged BLOB handle until it is transferred to the runtime. */
class StagedHandle {
public:
    StagedHandle() = default;
    ~StagedHandle() {
        if (h_) PA_DisposeHandle(h_);
    }
    StagedHandle(const StagedHandle &) = delete;
    StagedHandle &operator=(const StagedHandle &) = delete;

    bool stage(const uint8_t *data, size_t len) {
        if (len == 0) return true; /* transfer a null handle: empty BLOB */
        if (len > 0x7FFFFFFF) return false;
        h_ = PA_NewHandle((PA_long32)len);
        if (!h_ || PA_GetLastError() != eER_NoErr) return false;
        char *p = PA_LockHandle(h_);
        if (!p) return false;
        memcpy(p, data, len);
        PA_UnlockHandle(h_);
        return true;
    }

    PA_Handle release() {
        PA_Handle h = h_;
        h_ = nullptr;
        return h;
    }

private:
    PA_Handle h_ = nullptr;
};

void selection_error(PA_long32 proc, PA_long32 sel, int32_t code, const char *ascii) {
    std::vector<uint16_t> m;
    for (const char *c = ascii; *c; ++c) m.push_back((uint16_t)(unsigned char)*c);
    dbgw_set_selection_error(proc, sel, code, m.data(), m.size());
}

/* Bytes of the first representation stored in a 4D picture. */
std::vector<uint8_t> picture_bytes(PA_Picture pict) {
    std::vector<uint8_t> out;
    if (!pict) return out;
    PA_Handle h = PA_NewHandle(0);
    if (!h) return out;
    PA_GetPictureData(pict, 1, h);
    if (PA_GetLastError() == eER_NoErr) {
        PA_long32 size = PA_GetHandleSize(h);
        char *p = PA_LockHandle(h);
        if (p && size > 0) out.assign((uint8_t *)p, (uint8_t *)p + size);
        PA_UnlockHandle(h);
    }
    PA_DisposeHandle(h);
    return out;
}

/* ------------------------------------------------------------------ */
/* Commands                                                             */

void DBGateway_Connect(PA_PluginParameters params, PA_long32 proc) {
    TextArg host = text_param(params, 1);
    TextArg cs = text_param(params, 2);
    int32_t id = 0;
    blocking(proc, [&] { id = dbgw_connect(proc, host.ptr, host.len, cs.ptr, cs.len); });
    PA_ReturnLong(params, id);
}

void DBGateway_Close(PA_PluginParameters params, PA_long32 proc) {
    PA_long32 conn = PA_GetLongParameter(params, 1);
    blocking(proc, [&] { dbgw_close(proc, conn); });
}

void DBGateway_ErrorCode(PA_PluginParameters params, PA_long32 proc) {
    PA_ReturnLong(params, dbgw_error_code(proc, PA_GetLongParameter(params, 1)));
}

void DBGateway_ErrorString(PA_PluginParameters params, PA_long32 proc) {
    return_text(params, dbgw_error_string(proc, PA_GetLongParameter(params, 1)));
}

void DBGateway_Select(PA_PluginParameters params, PA_long32 proc) {
    PA_long32 conn = PA_GetLongParameter(params, 1);
    TextArg sql = text_param(params, 2);
    int32_t id = 0;
    blocking(proc, [&] { id = dbgw_select(proc, conn, sql.ptr, sql.len); });
    PA_ReturnLong(params, id);
}

void DBGateway_Execute(PA_PluginParameters params, PA_long32 proc) {
    PA_long32 conn = PA_GetLongParameter(params, 1);
    TextArg sql = text_param(params, 2);
    blocking(proc, [&] { dbgw_execute(proc, conn, sql.ptr, sql.len); });
}

void DBGateway_FieldCount(PA_PluginParameters params, PA_long32 proc) {
    PA_ReturnLong(params, dbgw_field_count(proc, PA_GetLongParameter(params, 1)));
}

void DBGateway_FieldName(PA_PluginParameters params, PA_long32 proc) {
    DbgwU16 s{nullptr, 0};
    if (dbgw_field_name(proc, PA_GetLongParameter(params, 1), PA_GetLongParameter(params, 2), &s))
        set_text_param(params, 3, s);
}

void DBGateway_NextRow(PA_PluginParameters params, PA_long32 proc) {
    PA_long32 sel = PA_GetLongParameter(params, 1);
    int32_t r = 0;
    blocking(proc, [&] { r = dbgw_next_row(proc, sel); });
    PA_ReturnLong(params, r);
}

void DBGateway_CloseSelect(PA_PluginParameters params, PA_long32 proc) {
    PA_long32 sel = PA_GetLongParameter(params, 1);
    blocking(proc, [&] { dbgw_close_select(proc, sel); });
}

/* Getters can fetch a large deferred value from the gateway, so they run
 * through the worker as well. */

void GetText(PA_PluginParameters params, PA_long32 proc) {
    PA_long32 sel = PA_GetLongParameter(params, 1), idx = PA_GetLongParameter(params, 2);
    DbgwU16 s{nullptr, 0};
    int32_t ok = 0;
    blocking(proc, [&] { ok = dbgw_get_text(proc, sel, idx, &s); });
    if (ok) set_text_param(params, 3, s);
}

void DBGateway_GetIntegerField(PA_PluginParameters params, PA_long32 proc) {
    PA_long32 sel = PA_GetLongParameter(params, 1), idx = PA_GetLongParameter(params, 2);
    int16_t v = 0;
    int32_t ok = 0;
    blocking(proc, [&] { ok = dbgw_get_integer(proc, sel, idx, &v); });
    if (ok) PA_SetShortParameter(params, 3, v);
}

void DBGateway_GetRealField(PA_PluginParameters params, PA_long32 proc) {
    PA_long32 sel = PA_GetLongParameter(params, 1), idx = PA_GetLongParameter(params, 2);
    double v = 0;
    int32_t ok = 0;
    blocking(proc, [&] { ok = dbgw_get_real(proc, sel, idx, &v); });
    if (ok) PA_SetDoubleParameter(params, 3, v);
}

void DBGateway_GetLongIntField(PA_PluginParameters params, PA_long32 proc) {
    PA_long32 sel = PA_GetLongParameter(params, 1), idx = PA_GetLongParameter(params, 2);
    int32_t v = 0, ok = 0;
    blocking(proc, [&] { ok = dbgw_get_longint(proc, sel, idx, &v); });
    if (ok) PA_SetLongParameter(params, 3, v);
}

void DBGateway_GetPictureField(PA_PluginParameters params, PA_long32 proc) {
    PA_long32 sel = PA_GetLongParameter(params, 1), idx = PA_GetLongParameter(params, 2);
    DbgwBytes b{nullptr, 0};
    int32_t ok = 0;
    blocking(proc, [&] { ok = dbgw_get_picture(proc, sel, idx, &b); });
    if (!ok) return;
    if (b.len == 0) {
        dbgw_free_bytes(b);
        PA_SetPictureParameter(params, 3, nullptr); /* empty picture */
        return;
    }
    if (b.len > 0x7FFFFFFF) {
        dbgw_free_bytes(b);
        selection_error(proc, sel, DBGW_ERR_CONVERSION, "picture data is too large for 4D");
        return;
    }
    PA_Picture pict = PA_CreatePicture(b.ptr, (PA_long32)b.len);
    PA_ErrorCode err = PA_GetLastError();
    dbgw_free_bytes(b);
    if (!pict || err != eER_NoErr) {
        if (pict) PA_DisposePicture(pict);
        selection_error(proc, sel, DBGW_ERR_CONVERSION,
                        "the field data is not in a picture format that 4D can read; use DBGateway_GetBlobField");
        return;
    }
    PA_SetPictureParameter(params, 3, pict); /* runtime takes ownership */
}

void DBGateway_GetBlobField(PA_PluginParameters params, PA_long32 proc) {
    PA_long32 sel = PA_GetLongParameter(params, 1), idx = PA_GetLongParameter(params, 2);
    DbgwBytes b{nullptr, 0};
    int32_t ok = 0;
    blocking(proc, [&] { ok = dbgw_get_blob(proc, sel, idx, &b); });
    if (!ok) return;
    StagedHandle staged;
    bool good = staged.stage(b.ptr, b.len);
    dbgw_free_bytes(b);
    if (!good) {
        selection_error(proc, sel, DBGW_ERR_INTERNAL, "cannot allocate the BLOB");
        return; /* caller's BLOB unchanged */
    }
    PA_SetBlobHandleParameter(params, 3, staged.release());
}

void DBGateway_GetDateField(PA_PluginParameters params, PA_long32 proc) {
    PA_long32 sel = PA_GetLongParameter(params, 1), idx = PA_GetLongParameter(params, 2);
    DbgwDate d{0, 0, 0};
    int32_t ok = 0;
    blocking(proc, [&] { ok = dbgw_get_date(proc, sel, idx, &d); });
    if (ok) PA_SetDateParameter(params, 3, d.day, d.month, d.year);
}

void DBGateway_GetTimeField(PA_PluginParameters params, PA_long32 proc) {
    PA_long32 sel = PA_GetLongParameter(params, 1), idx = PA_GetLongParameter(params, 2);
    int32_t v = 0, ok = 0;
    blocking(proc, [&] { ok = dbgw_get_time(proc, sel, idx, &v); });
    if (ok) PA_SetTimeParameter(params, 3, v);
}

/* Parameters are stored locally by the library: no network wait. */

void AddText(PA_PluginParameters params, PA_long32 proc, int32_t is_string) {
    TextArg v = text_param(params, 3);
    dbgw_add_text(proc, PA_GetLongParameter(params, 1), PA_GetLongParameter(params, 2), v.ptr, v.len, is_string);
}

void DBGateway_AddIntegerParameter(PA_PluginParameters params, PA_long32 proc) {
    dbgw_add_integer(proc, PA_GetLongParameter(params, 1), PA_GetLongParameter(params, 2),
                     PA_GetShortParameter(params, 3));
}

void DBGateway_AddLongIntParameter(PA_PluginParameters params, PA_long32 proc) {
    dbgw_add_longint(proc, PA_GetLongParameter(params, 1), PA_GetLongParameter(params, 2),
                     PA_GetLongParameter(params, 3));
}

void DBGateway_AddRealParameter(PA_PluginParameters params, PA_long32 proc) {
    dbgw_add_real(proc, PA_GetLongParameter(params, 1), PA_GetLongParameter(params, 2),
                  PA_GetDoubleParameter(params, 3));
}

void DBGateway_AddDateParameter(PA_PluginParameters params, PA_long32 proc) {
    short d = 0, m = 0, y = 0;
    PA_GetDateParameter(params, 3, &d, &m, &y);
    dbgw_add_date(proc, PA_GetLongParameter(params, 1), PA_GetLongParameter(params, 2), d, m, y);
}

void DBGateway_AddPictureParameter(PA_PluginParameters params, PA_long32 proc) {
    std::vector<uint8_t> bytes = picture_bytes(PA_GetPictureParameter(params, 3));
    dbgw_add_bytes(proc, PA_GetLongParameter(params, 1), PA_GetLongParameter(params, 2), bytes.data(), bytes.size(), 1);
}

void DBGateway_AddBlobParameter(PA_PluginParameters params, PA_long32 proc) {
    PA_Handle h = PA_GetBlobHandleParameter(params, 3);
    const uint8_t *data = nullptr;
    size_t len = 0;
    if (h) {
        PA_long32 size = PA_GetHandleSize(h);
        char *p = PA_LockHandle(h);
        if (p && size > 0) {
            data = (const uint8_t *)p;
            len = (size_t)size;
        }
        dbgw_add_bytes(proc, PA_GetLongParameter(params, 1), PA_GetLongParameter(params, 2), data, len, 0);
        PA_UnlockHandle(h);
    } else {
        dbgw_add_bytes(proc, PA_GetLongParameter(params, 1), PA_GetLongParameter(params, 2), nullptr, 0, 0);
    }
}

void pin_module() {
    /* The library and worker threads must never outlive the mapped code. */
#if defined(__APPLE__)
    Dl_info info;
    if (dladdr((const void *)&PluginMain, &info) && info.dli_fname)
        dlopen(info.dli_fname, RTLD_LAZY | RTLD_NOLOAD | RTLD_NODELETE);
#elif defined(_WIN32)
    HMODULE module = nullptr;
    GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
                       (LPCWSTR)&PluginMain, &module);
#endif
}

} // namespace

void PluginMain(PA_long32 selector, PA_PluginParameters params) {
    try {
        switch (selector) {
            case kInitPlugin:
            case kServerInitPlugin:
                pin_module();
                return;
            case kDeinitPlugin:
            case kServerDeinitPlugin:
                dbgw_shutdown();
                drop_all_workers();
                return;
            case kCloseProcess: {
                PA_long32 proc = PA_GetCurrentProcessNumber();
                dbgw_process_ended(proc);
                drop_worker(proc);
                return;
            }
            default:
                break;
        }
        if (selector < 1 || selector > 27) return;
        PA_long32 proc = PA_GetCurrentProcessNumber();
        switch (selector) {
            case 1: DBGateway_Connect(params, proc); break;
            case 2: DBGateway_Close(params, proc); break;
            case 3: DBGateway_ErrorCode(params, proc); break;
            case 4: DBGateway_ErrorString(params, proc); break;
            case 5: DBGateway_Select(params, proc); break;
            case 6: DBGateway_Execute(params, proc); break;
            case 7: DBGateway_FieldCount(params, proc); break;
            case 8: DBGateway_FieldName(params, proc); break;
            case 9: DBGateway_NextRow(params, proc); break;
            case 10: DBGateway_CloseSelect(params, proc); break;
            case 11: GetText(params, proc); break; /* GetStringField */
            case 12: GetText(params, proc); break; /* GetTextField */
            case 13: DBGateway_GetIntegerField(params, proc); break;
            case 14: DBGateway_GetRealField(params, proc); break;
            case 15: DBGateway_GetLongIntField(params, proc); break;
            case 16: DBGateway_GetPictureField(params, proc); break;
            case 17: DBGateway_GetBlobField(params, proc); break;
            case 18: DBGateway_GetDateField(params, proc); break;
            case 19: DBGateway_GetTimeField(params, proc); break;
            case 20: AddText(params, proc, 1); break; /* AddStringParameter */
            case 21: AddText(params, proc, 0); break; /* AddTextParameter */
            case 22: DBGateway_AddIntegerParameter(params, proc); break;
            case 23: DBGateway_AddLongIntParameter(params, proc); break;
            case 24: DBGateway_AddRealParameter(params, proc); break;
            case 25: DBGateway_AddDateParameter(params, proc); break;
            case 26: DBGateway_AddPictureParameter(params, proc); break;
            case 27: DBGateway_AddBlobParameter(params, proc); break;
        }
    } catch (...) {
        /* Never let a C++ exception reach the 4D runtime. */
    }
}
