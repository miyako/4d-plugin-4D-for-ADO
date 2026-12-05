// Shared pieces of the ADO and OLE DB adapters.
#pragma once

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#include <oleauto.h>

#include <algorithm>
#include <condition_variable>
#include <cstdint>
#include <cstring>
#include <cwchar>
#include <exception>
#include <functional>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

#include "dbgw_com.h"

namespace dbgw {

// An error to report through DbgwComError.
struct BridgeError {
    int32_t code = DBGW_COM_E_BACKEND;
    std::wstring message;
    std::wstring sqlstate;
    int64_t native = 0;
    bool has_native = false;
};

// Thrown inside adapters; caught at the C boundary.
struct BridgeException {
    BridgeError error;
};

[[noreturn]] void fail(int32_t code, const std::wstring &message);
std::wstring hresult_text(HRESULT hr);
// Protocol error code for a failed HRESULT (timeouts and cancellation are
// recognized; everything else is `fallback`).
int32_t code_for_hresult(HRESULT hr, int32_t fallback);

struct Column {
    std::wstring name;
    int32_t family = DBGW_CELL_TEXT;
    int32_t native_type = 0;
    uint64_t size = 0;
    int16_t scale = 0;
    int32_t nullable = -1;
};

struct Cell {
    int32_t kind = DBGW_CELL_NULL;
    int32_t parts[7] = {0, 0, 0, 0, 0, 0, 0};
    int64_t i = 0;
    double f = 0;
    std::wstring text;
    std::vector<uint8_t> bytes;
};

// Family for an ADO DataTypeEnum / OLE DB DBTYPE value (shared numbering).
int32_t family_for_type(int32_t type);
// Converts a VARIANT read from a column of `family` into a cell.
void variant_to_cell(const VARIANT &v, int32_t family, int64_t max_cell, Cell &out);
// Exact decimal text of a DECIMAL / CY value.
std::wstring decimal_text(const DECIMAL &d);
std::wstring currency_text(const CY &c);
// Canonical decimal text from a provider's conversion: no '+' sign, a zero
// before a leading point ("-.5" -> "-0.5"), no trailing point ("5." -> "5").
std::wstring normalize_decimal(std::wstring s);
// OLE automation date (VT_DATE) to y, m, d, H, M, S, ns.
void ole_date_parts(double date, int32_t parts[7]);
double ole_date_from_ymd(int32_t y, int32_t m, int32_t d);
void check_cell_size(int64_t bytes, int64_t max_cell);

// Runs functions on one dedicated thread that owns its COM apartment.
class Worker {
public:
    explicit Worker(DWORD coinit);
    ~Worker();
    Worker(const Worker &) = delete;
    Worker &operator=(const Worker &) = delete;
    // Run `f` on the worker thread and wait; exceptions are rethrown here.
    void run(const std::function<void()> &f);
    HRESULT init_result() const { return init_hr_; }

private:
    void loop(DWORD coinit);
    std::mutex call_mutex_;  // one caller at a time
    std::mutex m_;
    std::condition_variable cv_;
    const std::function<void()> *job_ = nullptr;
    bool done_ = false;
    bool stop_ = false;
    bool ready_ = false;
    std::exception_ptr ex_;
    HRESULT init_hr_ = E_FAIL;
    std::thread thread_;
};

class Cursor;

class Connection {
public:
    explicit Connection(DWORD coinit) : worker(coinit) {}
    virtual ~Connection() = default;
    // All methods below except cancel() run on `worker`.
    virtual void open(const std::wstring &conn_str, int32_t login_timeout, int32_t command_timeout) = 0;
    virtual void close() = 0;
    virtual std::wstring dbms_name() = 0;
    virtual std::wstring provider_name() = 0;
    virtual int64_t exec(const std::wstring &sql, const DbgwComParam *params, int32_t n, int32_t timeout) = 0;
    virtual Cursor *query(const std::wstring &sql, const DbgwComParam *params, int32_t n, int32_t timeout) = 0;
    virtual void reset() = 0;
    // Called on any thread.
    virtual bool cancel() = 0;
    virtual bool can_cancel() = 0;

    Worker worker;
};

class Cursor {
public:
    virtual ~Cursor() = default;  // runs on the connection's worker
    // Fills `row` with one cell per column; false at the end.
    virtual bool next(std::vector<Cell> &row, int64_t max_cell) = 0;

    Connection *conn = nullptr;
    std::vector<Column> columns;
    std::vector<DbgwComColumn> c_columns;  // views of `columns` for the C side
};

Connection *new_ado_connection();
Connection *new_oledb_connection();
// Throws when the backend cannot be used on this machine.
void check_ado();
void check_oledb();

// Owns a COM interface pointer.
template <class T>
class Ptr {
public:
    Ptr() = default;
    ~Ptr() { reset(); }
    Ptr(const Ptr &) = delete;
    Ptr &operator=(const Ptr &) = delete;
    T **out() {
        reset();
        return &p_;
    }
    void **void_out() { return reinterpret_cast<void **>(out()); }
    T *operator->() const { return p_; }
    T *get() const { return p_; }
    explicit operator bool() const { return p_ != nullptr; }
    void reset() {
        if (p_) {
            p_->Release();
            p_ = nullptr;
        }
    }
    void attach(T *p) {
        reset();
        p_ = p;
    }

private:
    T *p_ = nullptr;
};

}  // namespace dbgw
