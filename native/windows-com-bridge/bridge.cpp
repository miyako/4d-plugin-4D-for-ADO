// C boundary: forwards each call to the connection's worker thread and turns
// exceptions into DbgwComError values.
#include "common.hpp"

#include <objbase.h>

using namespace dbgw;

namespace {

uint16_t *copy_string(const std::wstring &s, int32_t *len) {
    if (len) *len = (int32_t)s.size();
    auto *p = (uint16_t *)CoTaskMemAlloc((s.size() + 1) * sizeof(uint16_t));
    if (!p) return nullptr;
    memcpy(p, s.data(), s.size() * sizeof(uint16_t));
    p[s.size()] = 0;
    return p;
}

void set_error(DbgwComError *err, const BridgeError &e) {
    if (!err) return;
    err->code = e.code;
    err->message = e.message.empty() ? nullptr : copy_string(e.message, &err->message_len);
    err->sqlstate = e.sqlstate.empty() ? nullptr : copy_string(e.sqlstate, &err->sqlstate_len);
    err->native = e.native;
    err->has_native = e.has_native ? 1 : 0;
}

void clear_error(DbgwComError *err) {
    if (err) memset(err, 0, sizeof(*err));
}

// Runs `f`, converting every exception into `err`. Returns false on error.
template <class F>
bool guarded(DbgwComError *err, F &&f) {
    try {
        f();
        return true;
    } catch (const BridgeException &e) {
        set_error(err, e.error);
    } catch (const std::bad_alloc &) {
        BridgeError e;
        e.code = DBGW_COM_E_INTERNAL;
        e.message = L"out of memory";
        set_error(err, e);
    } catch (...) {
        BridgeError e;
        e.code = DBGW_COM_E_INTERNAL;
        e.message = L"unexpected exception in the COM bridge";
        set_error(err, e);
    }
    return false;
}

std::wstring wstr(const uint16_t *p, int64_t n) {
    return p && n > 0 ? std::wstring((const wchar_t *)p, (size_t)n) : std::wstring();
}

void fill_columns(Cursor *c) {
    c->c_columns.clear();
    for (const Column &col : c->columns) {
        DbgwComColumn cc{};
        cc.name = (uint16_t *)col.name.data();
        cc.name_len = (int32_t)col.name.size();
        cc.family = col.family;
        cc.native_type = col.native_type;
        cc.size = col.size;
        cc.scale = col.scale;
        cc.nullable = col.nullable;
        c->c_columns.push_back(cc);
    }
}

}  // namespace

extern "C" {

int32_t dbgw_com_check(int32_t kind, DbgwComError *err) {
    clear_error(err);
    return guarded(err, [&] {
        Worker w(kind == DBGW_COM_ADO ? COINIT_APARTMENTTHREADED : COINIT_MULTITHREADED);
        w.run([&] {
            if (kind == DBGW_COM_ADO) {
                check_ado();
            } else if (kind == DBGW_COM_OLEDB) {
                check_oledb();
            } else {
                fail(DBGW_COM_E_UNAVAILABLE, L"unknown COM backend");
            }
        });
    }) ? 1 : 0;
}

void *dbgw_com_open(int32_t kind, const uint16_t *conn_str, int64_t conn_str_len, int32_t login_timeout,
                    int32_t command_timeout, DbgwComError *err) {
    clear_error(err);
    Connection *conn = nullptr;
    bool ok = guarded(err, [&] {
        conn = kind == DBGW_COM_ADO ? new_ado_connection() : new_oledb_connection();
        const std::wstring cs = wstr(conn_str, conn_str_len);
        conn->worker.run([&] { conn->open(cs, login_timeout, command_timeout); });
    });
    if (!ok && conn) {
        guarded(nullptr, [&] { conn->worker.run([&] { conn->close(); }); });
        delete conn;
        conn = nullptr;
    }
    return conn;
}

void dbgw_com_close(void *p) {
    auto *conn = (Connection *)p;
    if (!conn) return;
    guarded(nullptr, [&] { conn->worker.run([&] { conn->close(); }); });
    delete conn;  // joins the worker thread
}

void dbgw_com_info(void *p, uint16_t **dbms, int32_t *dbms_len, uint16_t **provider, int32_t *provider_len) {
    auto *conn = (Connection *)p;
    *dbms = nullptr;
    *provider = nullptr;
    std::wstring d, v;
    guarded(nullptr, [&] {
        conn->worker.run([&] {
            d = conn->dbms_name();
            v = conn->provider_name();
        });
    });
    if (!d.empty()) *dbms = copy_string(d, dbms_len);
    if (!v.empty()) *provider = copy_string(v, provider_len);
}

int32_t dbgw_com_exec(void *p, const uint16_t *sql, int64_t sql_len, const DbgwComParam *params, int32_t nparams,
                      int32_t timeout, int64_t *affected, DbgwComError *err) {
    clear_error(err);
    auto *conn = (Connection *)p;
    *affected = -1;
    return guarded(err, [&] {
        const std::wstring s = wstr(sql, sql_len);
        conn->worker.run([&] { *affected = conn->exec(s, params, nparams, timeout); });
    }) ? 1 : 0;
}

void *dbgw_com_query(void *p, const uint16_t *sql, int64_t sql_len, const DbgwComParam *params, int32_t nparams,
                     int32_t timeout, DbgwComError *err) {
    clear_error(err);
    auto *conn = (Connection *)p;
    Cursor *cur = nullptr;
    guarded(err, [&] {
        const std::wstring s = wstr(sql, sql_len);
        conn->worker.run([&] {
            cur = conn->query(s, params, nparams, timeout);
            cur->conn = conn;
            fill_columns(cur);
        });
    });
    return cur;
}

int32_t dbgw_com_columns(void *p, const DbgwComColumn **columns) {
    auto *cur = (Cursor *)p;
    *columns = cur->c_columns.empty() ? nullptr : cur->c_columns.data();
    return (int32_t)cur->c_columns.size();
}

int32_t dbgw_com_next(void *p, DbgwComCell *cells, int64_t max_cell, DbgwComError *err) {
    clear_error(err);
    auto *cur = (Cursor *)p;
    const size_t n = cur->columns.size();
    memset(cells, 0, n * sizeof(DbgwComCell));
    std::vector<Cell> row;
    bool have = false;
    if (!guarded(err, [&] { cur->conn->worker.run([&] { have = cur->next(row, max_cell); }); })) return -1;
    if (!have) return 0;
    for (size_t i = 0; i < n && i < row.size(); ++i) {
        Cell &c = row[i];
        DbgwComCell &o = cells[i];
        o.kind = c.kind;
        memcpy(o.parts, c.parts, sizeof(o.parts));
        o.i = c.i;
        o.f = c.f;
        if (c.kind == DBGW_CELL_TEXT || c.kind == DBGW_CELL_DECIMAL) {
            int32_t len = 0;
            o.text = copy_string(c.text, &len);
            o.text_len = len;
        } else if (c.kind == DBGW_CELL_BYTES) {
            o.bytes_len = (int64_t)c.bytes.size();
            o.bytes = (uint8_t *)CoTaskMemAlloc(c.bytes.empty() ? 1 : c.bytes.size());
            if (!c.bytes.empty()) memcpy(o.bytes, c.bytes.data(), c.bytes.size());
        }
    }
    return 1;
}

void dbgw_com_free_cells(DbgwComCell *cells, int32_t n) {
    for (int32_t i = 0; i < n; ++i) {
        CoTaskMemFree(cells[i].text);
        CoTaskMemFree(cells[i].bytes);
        cells[i].text = nullptr;
        cells[i].bytes = nullptr;
    }
}

void dbgw_com_cursor_close(void *p) {
    auto *cur = (Cursor *)p;
    if (!cur) return;
    Connection *conn = cur->conn;
    guarded(nullptr, [&] { conn->worker.run([&] { delete cur; }); });
}

int32_t dbgw_com_cancel(void *p) {
    auto *conn = (Connection *)p;
    bool r = false;
    guarded(nullptr, [&] { r = conn->cancel(); });
    return r ? 1 : 0;
}

int32_t dbgw_com_can_cancel(void *p) {
    return ((Connection *)p)->can_cancel() ? 1 : 0;
}

int32_t dbgw_com_reset(void *p, DbgwComError *err) {
    clear_error(err);
    auto *conn = (Connection *)p;
    return guarded(err, [&] { conn->worker.run([&] { conn->reset(); }); }) ? 1 : 0;
}

void dbgw_com_free_error(DbgwComError *err) {
    if (!err) return;
    CoTaskMemFree(err->message);
    CoTaskMemFree(err->sqlstate);
    memset(err, 0, sizeof(*err));
}

void dbgw_com_free_string(uint16_t *s) {
    CoTaskMemFree(s);
}

}  // extern "C"
