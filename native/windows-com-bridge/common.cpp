#include "common.hpp"

#include <cwctype>

#include <algorithm>
#include <cmath>
#include <cstdio>

namespace dbgw {

void fail(int32_t code, const std::wstring &message) {
    BridgeException e;
    e.error.code = code;
    e.error.message = message;
    throw e;
}

std::wstring hresult_text(HRESULT hr) {
    wchar_t *buf = nullptr;
    DWORD n = FormatMessageW(FORMAT_MESSAGE_ALLOCATE_BUFFER | FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS,
                             nullptr, (DWORD)hr, 0, (LPWSTR)&buf, 0, nullptr);
    std::wstring s;
    if (n && buf) {
        s.assign(buf, n);
        while (!s.empty() && (s.back() == L'\r' || s.back() == L'\n' || s.back() == L' ')) s.pop_back();
    }
    if (buf) LocalFree(buf);
    wchar_t code[32];
    swprintf(code, 32, L"HRESULT 0x%08lX", (unsigned long)hr);
    return s.empty() ? std::wstring(code) : s + L" (" + code + L")";
}

int32_t code_for_hresult(HRESULT hr, int32_t fallback) {
    switch ((uint32_t)hr) {
        case 0x80040E31u:  // DB_E_ABORTLIMITREACHED: command or login timeout
            return DBGW_COM_E_TIMEOUT;
        case 0x80040E4Eu:  // DB_E_CANCELED
            return DBGW_COM_E_CANCELLED;
        default:
            return fallback;
    }
}

int32_t family_for_type(int32_t t) {
    switch (t) {
        case 2: case 3: case 16: case 17: case 18: case 19: case 20:  // I2 I4 I1 UI1 UI2 UI4 I8
            return DBGW_CELL_INT;
        case 21:  // UI8 may exceed Int64
            return DBGW_CELL_DECIMAL;
        case 4: case 5:  // R4 R8
            return DBGW_CELL_FLOAT;
        case 6: case 14: case 131: case 139:  // CY DECIMAL NUMERIC VARNUMERIC
            return DBGW_CELL_DECIMAL;
        case 11:  // BOOL
            return DBGW_CELL_BOOL;
        case 133:  // DBDATE
            return DBGW_CELL_DATE;
        case 134: case 145:  // DBTIME, DBTIME2
            return DBGW_CELL_TIME;
        case 7: case 135: case 64: case 146:  // DATE DBTIMESTAMP FILETIME DBTIMESTAMPOFFSET
            return DBGW_CELL_TIMESTAMP;
        case 128: case 204: case 205:  // BYTES VARBINARY LONGVARBINARY
            return DBGW_CELL_BYTES;
        default:  // strings, GUID, VARIANT and anything else: text
            return DBGW_CELL_TEXT;
    }
}

void check_cell_size(int64_t bytes, int64_t max_cell) {
    if (max_cell > 0 && bytes > max_cell) {
        fail(DBGW_COM_E_LIMIT, L"value of " + std::to_wstring(bytes) + L" bytes exceeds limits.max_cell_bytes (" +
                                   std::to_wstring(max_cell) + L")");
    }
}

// Days since 1970-01-01 <-> civil date (proleptic Gregorian).
static int64_t days_from_civil(int64_t y, int64_t m, int64_t d) {
    y -= m <= 2;
    const int64_t era = (y >= 0 ? y : y - 399) / 400;
    const int64_t yoe = y - era * 400;
    const int64_t doy = (153 * (m > 2 ? m - 3 : m + 9) + 2) / 5 + d - 1;
    const int64_t doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    return era * 146097 + doe - 719468;
}

static void civil_from_days(int64_t z, int32_t &y, int32_t &m, int32_t &d) {
    z += 719468;
    const int64_t era = (z >= 0 ? z : z - 146096) / 146097;
    const int64_t doe = z - era * 146097;
    const int64_t yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    const int64_t doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    const int64_t mp = (5 * doy + 2) / 153;
    d = (int32_t)(doy - (153 * mp + 2) / 5 + 1);
    m = (int32_t)(mp < 10 ? mp + 3 : mp - 9);
    y = (int32_t)(yoe + era * 400 + (m <= 2));
}

static const int64_t OLE_EPOCH_DAYS = -25569;  // 1899-12-30

void ole_date_parts(double v, int32_t parts[7]) {
    // The integer part counts days from 1899-12-30 (toward zero); the
    // fractional part, always taken as positive, is the time of day.
    const double whole = std::trunc(v);
    int64_t ms = (int64_t)std::llround(std::fabs(v - whole) * 86400000.0);
    if (ms >= 86400000) ms = 86399999;
    civil_from_days(OLE_EPOCH_DAYS + (int64_t)whole, parts[0], parts[1], parts[2]);
    parts[3] = (int32_t)(ms / 3600000);
    parts[4] = (int32_t)(ms / 60000 % 60);
    parts[5] = (int32_t)(ms / 1000 % 60);
    parts[6] = (int32_t)(ms % 1000) * 1000000;
}

double ole_date_from_ymd(int32_t y, int32_t m, int32_t d) {
    return (double)(days_from_civil(y, m, d) - OLE_EPOCH_DAYS);
}

static std::wstring digits_with_scale(std::wstring digits, int scale, bool negative) {
    if (digits.empty()) digits = L"0";
    if (scale > 0) {
        if ((int)digits.size() <= scale) digits.insert(0, scale + 1 - digits.size(), L'0');
        digits.insert(digits.size() - scale, 1, L'.');
    }
    if (negative && digits.find_first_not_of(L"0.") != std::wstring::npos) digits.insert(0, 1, L'-');
    return digits;
}

std::wstring decimal_text(const DECIMAL &d) {
    uint32_t parts[3] = {(uint32_t)(d.Lo64 & 0xFFFFFFFFu), (uint32_t)(d.Lo64 >> 32), d.Hi32};
    std::wstring digits;
    while (parts[0] || parts[1] || parts[2]) {
        uint64_t rem = 0;
        for (int i = 2; i >= 0; --i) {
            const uint64_t cur = (rem << 32) | parts[i];
            parts[i] = (uint32_t)(cur / 10);
            rem = cur % 10;
        }
        digits.push_back((wchar_t)(L'0' + rem));
    }
    std::reverse(digits.begin(), digits.end());
    return digits_with_scale(digits, d.scale, (d.sign & DECIMAL_NEG) != 0);
}

std::wstring currency_text(const CY &c) {
    const bool neg = c.int64 < 0;
    const uint64_t mag = neg ? (uint64_t)0 - (uint64_t)c.int64 : (uint64_t)c.int64;
    return digits_with_scale(std::to_wstring(mag), 4, neg);
}

static void bytes_from_safearray(SAFEARRAY *sa, int64_t max_cell, Cell &out) {
    LONG lo = 0, hi = -1;
    if (SafeArrayGetDim(sa) != 1 || FAILED(SafeArrayGetLBound(sa, 1, &lo)) || FAILED(SafeArrayGetUBound(sa, 1, &hi))) {
        fail(DBGW_COM_E_CONVERSION, L"unexpected binary array shape");
    }
    const int64_t n = (int64_t)hi - lo + 1;
    check_cell_size(n, max_cell);
    out.kind = DBGW_CELL_BYTES;
    out.bytes.resize((size_t)std::max<int64_t>(n, 0));
    if (n > 0) {
        void *data = nullptr;
        if (FAILED(SafeArrayAccessData(sa, &data))) fail(DBGW_COM_E_CONVERSION, L"cannot read binary value");
        memcpy(out.bytes.data(), data, (size_t)n);
        SafeArrayUnaccessData(sa);
    }
}

std::wstring normalize_decimal(std::wstring s) {
    size_t a = 0, b = s.size();
    while (a < b && iswspace(s[a])) ++a;
    while (b > a && iswspace(s[b - 1])) --b;
    s = s.substr(a, b - a);
    std::wstring sign;
    if (!s.empty() && (s[0] == L'-' || s[0] == L'+')) {
        if (s[0] == L'-') sign = L"-";
        s.erase(0, 1);
    }
    if (!s.empty() && s[0] == L'.') s.insert(0, 1, L'0');
    if (!s.empty() && s.back() == L'.') s.pop_back();
    return sign + s;
}

void variant_to_cell(const VARIANT &v, int32_t family, int64_t max_cell, Cell &out) {
    out = Cell();
    switch (v.vt) {
        case VT_EMPTY:
        case VT_NULL:
            out.kind = DBGW_CELL_NULL;
            return;
        case VT_BOOL:
            out.kind = DBGW_CELL_BOOL;
            out.i = v.boolVal != VARIANT_FALSE;
            return;
        case VT_I1: out.kind = DBGW_CELL_INT; out.i = v.cVal; return;
        case VT_UI1: out.kind = DBGW_CELL_INT; out.i = v.bVal; return;
        case VT_I2: out.kind = DBGW_CELL_INT; out.i = v.iVal; return;
        case VT_UI2: out.kind = DBGW_CELL_INT; out.i = v.uiVal; return;
        case VT_I4: out.kind = DBGW_CELL_INT; out.i = v.lVal; return;
        case VT_UI4: out.kind = DBGW_CELL_INT; out.i = v.ulVal; return;
        case VT_INT: out.kind = DBGW_CELL_INT; out.i = v.intVal; return;
        case VT_UINT: out.kind = DBGW_CELL_INT; out.i = v.uintVal; return;
        case VT_I8: out.kind = DBGW_CELL_INT; out.i = v.llVal; return;
        case VT_UI8:
            if (v.ullVal <= (ULONGLONG)INT64_MAX) {
                out.kind = DBGW_CELL_INT;
                out.i = (int64_t)v.ullVal;
            } else {
                out.kind = DBGW_CELL_DECIMAL;
                out.text = std::to_wstring(v.ullVal);
            }
            return;
        case VT_R4: out.kind = DBGW_CELL_FLOAT; out.f = v.fltVal; return;
        case VT_R8: out.kind = DBGW_CELL_FLOAT; out.f = v.dblVal; return;
        case VT_CY:
            out.kind = DBGW_CELL_DECIMAL;
            out.text = currency_text(v.cyVal);
            return;
        case VT_DECIMAL:
            out.kind = DBGW_CELL_DECIMAL;
            out.text = decimal_text(v.decVal);
            return;
        case VT_DATE:
            ole_date_parts(v.date, out.parts);
            if (family == DBGW_CELL_DATE) {
                out.kind = DBGW_CELL_DATE;
            } else if (family == DBGW_CELL_TIME) {
                out.kind = DBGW_CELL_TIME;
            } else {
                out.kind = DBGW_CELL_TIMESTAMP;
            }
            return;
        case VT_BSTR: {
            const UINT n = v.bstrVal ? SysStringLen(v.bstrVal) : 0;
            check_cell_size((int64_t)n * 2, max_cell);
            out.kind = family == DBGW_CELL_DECIMAL ? DBGW_CELL_DECIMAL : DBGW_CELL_TEXT;
            out.text.assign(v.bstrVal ? v.bstrVal : L"", n);
            if (out.kind == DBGW_CELL_DECIMAL) out.text = normalize_decimal(out.text);
            return;
        }
        case VT_ARRAY | VT_UI1:
            bytes_from_safearray(v.parray, max_cell, out);
            return;
        default: {
            VARIANT s;
            VariantInit(&s);
            HRESULT hr = VariantChangeTypeEx(&s, const_cast<VARIANT *>(&v), LOCALE_INVARIANT, 0, VT_BSTR);
            if (FAILED(hr)) {
                fail(DBGW_COM_E_CONVERSION, L"unsupported value type VT " + std::to_wstring((int)v.vt));
            }
            const UINT n = SysStringLen(s.bstrVal);
            out.kind = DBGW_CELL_TEXT;
            out.text.assign(s.bstrVal ? s.bstrVal : L"", n);
            VariantClear(&s);
            check_cell_size((int64_t)n * 2, max_cell);
            return;
        }
    }
}

Worker::Worker(DWORD coinit) {
    thread_ = std::thread([this, coinit] { loop(coinit); });
    std::unique_lock<std::mutex> l(m_);
    cv_.wait(l, [this] { return ready_; });
}

Worker::~Worker() {
    {
        std::lock_guard<std::mutex> l(m_);
        stop_ = true;
    }
    cv_.notify_all();
    if (thread_.joinable()) thread_.join();
}

void Worker::loop(DWORD coinit) {
    const HRESULT hr = CoInitializeEx(nullptr, coinit);
    {
        std::lock_guard<std::mutex> l(m_);
        init_hr_ = hr;
        ready_ = true;
    }
    cv_.notify_all();
    for (;;) {
        const std::function<void()> *job = nullptr;
        {
            std::unique_lock<std::mutex> l(m_);
            cv_.wait(l, [this] { return job_ != nullptr || stop_; });
            if (!job_) break;
            job = job_;
        }
        std::exception_ptr ex;
        try {
            (*job)();
        } catch (...) {
            ex = std::current_exception();
        }
        {
            std::lock_guard<std::mutex> l(m_);
            job_ = nullptr;
            ex_ = ex;
            done_ = true;
        }
        cv_.notify_all();
    }
    if (SUCCEEDED(hr)) CoUninitialize();
}

void Worker::run(const std::function<void()> &f) {
    if (FAILED(init_hr_)) fail(DBGW_COM_E_INTERNAL, L"COM initialization failed: " + hresult_text(init_hr_));
    if (std::this_thread::get_id() == thread_.get_id()) {
        f();
        return;
    }
    std::lock_guard<std::mutex> call(call_mutex_);
    std::exception_ptr ex;
    {
        std::lock_guard<std::mutex> l(m_);
        job_ = &f;
        done_ = false;
    }
    cv_.notify_all();
    {
        std::unique_lock<std::mutex> l(m_);
        cv_.wait(l, [this] { return done_; });
        ex = ex_;
        ex_ = nullptr;
    }
    if (ex) std::rethrow_exception(ex);
}

}  // namespace dbgw
