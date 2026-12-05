// OLE DB adapter: a data source created through the OLE DB service
// components (IDataInitialize), so any installed provider and the standard
// "Provider=...;..." connection strings work, including pooling settings.
//
// Every connection lives on its own multithreaded-apartment worker
// (common.hpp). The command being executed is kept so ICommand::Cancel can be
// called from another thread.
#include "common.hpp"

// Defines the OLE DB GUID constants (DBPROPSET_*, DBGUID_DEFAULT, DB_NULLID)
// in this translation unit, the only one that uses them.
#define DBINITCONSTANTS
#include <oledb.h>
#include <oledberr.h>
#include <msdasc.h>

#include <cstddef>

namespace dbgw {
namespace {

std::wstring bstr_text(BSTR b) {
    return b ? std::wstring(b, SysStringLen(b)) : std::wstring();
}

// Error records of the last failed call on this thread (IErrorRecords, with
// ISQLErrorInfo for SQLSTATE and native error where the provider gives them).
[[noreturn]] void throw_oledb(HRESULT hr, int32_t fallback, const wchar_t *what) {
    BridgeError be;
    be.code = code_for_hresult(hr, fallback);
    IErrorInfo *ei = nullptr;
    if (GetErrorInfo(0, &ei) == S_OK && ei) {
        Ptr<IErrorRecords> recs;
        if (SUCCEEDED(ei->QueryInterface(__uuidof(IErrorRecords), recs.void_out())) && recs) {
            ULONG n = 0;
            recs->GetRecordCount(&n);
            for (ULONG i = 0; i < n; ++i) {
                Ptr<IErrorInfo> rec;
                if (SUCCEEDED(recs->GetErrorInfo(i, GetUserDefaultLCID(), rec.out())) && rec) {
                    BSTR d = nullptr;
                    if (SUCCEEDED(rec->GetDescription(&d)) && d) {
                        const std::wstring t = bstr_text(d);
                        if (!t.empty()) {
                            if (!be.message.empty()) be.message += L"; ";
                            be.message += t;
                        }
                    }
                    SysFreeString(d);
                }
                Ptr<IUnknown> custom;
                if (be.sqlstate.empty() && SUCCEEDED(recs->GetCustomErrorObject(i, __uuidof(ISQLErrorInfo), custom.out())) &&
                    custom) {
                    Ptr<ISQLErrorInfo> sql;
                    if (SUCCEEDED(custom->QueryInterface(__uuidof(ISQLErrorInfo), sql.void_out())) && sql) {
                        BSTR state = nullptr;
                        LONG native = 0;
                        if (SUCCEEDED(sql->GetSQLInfo(&state, &native))) {
                            be.sqlstate = bstr_text(state);
                            be.native = native;
                            be.has_native = true;
                        }
                        SysFreeString(state);
                    }
                }
            }
        } else {
            BSTR d = nullptr;
            if (SUCCEEDED(ei->GetDescription(&d))) be.message = bstr_text(d);
            SysFreeString(d);
        }
        ei->Release();
    }
    if (be.message.empty()) be.message = std::wstring(what) + L": " + hresult_text(hr);
    if (be.sqlstate == L"HYT00" || be.sqlstate == L"HYT01") be.code = DBGW_COM_E_TIMEOUT;
    if (be.sqlstate.empty()) {
        wchar_t buf[16];
        swprintf(buf, 16, L"0x%08lX", (unsigned long)hr);
        be.sqlstate = buf;
    }
    throw BridgeException{be};
}

void check(HRESULT hr, int32_t fallback, const wchar_t *what) {
    if (FAILED(hr)) throw_oledb(hr, fallback, what);
}

// One value slot; accessors bind value, length and status into it.
struct Slot {
    union {
        VARIANT var;
        void *ptr;
        int16_t i2;
        int32_t i4;
        double r8;
        DBDATE date;
        DBTIME time;
        DBTIMESTAMP ts;
    } v;
    DBLENGTH len;
    DBSTATUS status;
};

DBBINDING binding(DBORDINAL ordinal, DBTYPE type, DBPARAMIO io, size_t base) {
    DBBINDING b{};
    b.iOrdinal = ordinal;
    b.obValue = base + offsetof(Slot, v);
    b.obLength = base + offsetof(Slot, len);
    b.obStatus = base + offsetof(Slot, status);
    b.dwPart = DBPART_VALUE | DBPART_LENGTH | DBPART_STATUS;
    b.dwMemOwner = DBMEMOWNER_CLIENTOWNED;
    b.eParamIO = io;
    b.cbMaxLen = sizeof(Slot::v);
    b.wType = type;
    b.bPrecision = 0;
    b.bScale = 0;
    return b;
}

// Native type used to fetch a column of `family`.
DBTYPE fetch_type(int32_t family) {
    switch (family) {
        case DBGW_CELL_DECIMAL: return DBTYPE_WSTR | DBTYPE_BYREF;  // exact digits
        case DBGW_CELL_TEXT: return DBTYPE_WSTR | DBTYPE_BYREF;
        case DBGW_CELL_BYTES: return DBTYPE_BYTES | DBTYPE_BYREF;
        case DBGW_CELL_DATE: return DBTYPE_DBDATE;
        case DBGW_CELL_TIME: return DBTYPE_DBTIME;
        case DBGW_CELL_TIMESTAMP: return DBTYPE_DBTIMESTAMP;
        default: return DBTYPE_VARIANT;  // integers, floats, booleans
    }
}

class OleDbConnection;

class OleDbCursor : public Cursor {
public:
    OleDbCursor(IRowset *rowset);
    ~OleDbCursor() override;
    bool next(std::vector<Cell> &row, int64_t max_cell) override;

private:
    void read(size_t i, Cell &out, int64_t max_cell);
    Ptr<IRowset> rowset_;
    Ptr<IAccessor> accessor_;
    std::vector<HACCESSOR> accessors_;  // one per column, fetched in order
    std::vector<DBTYPE> types_;
    std::vector<DBORDINAL> ordinals_;
    HROW row_ = DB_NULL_HROW;
    bool have_row_ = false;
    bool end_ = false;
};

OleDbCursor::OleDbCursor(IRowset *rowset) {
    if (!rowset) return;  // statement without a result set
    rowset->AddRef();
    rowset_.attach(rowset);

    Ptr<IColumnsInfo> info;
    check(rowset_->QueryInterface(__uuidof(IColumnsInfo), info.void_out()), DBGW_COM_E_BACKEND, L"IColumnsInfo");
    DBORDINAL n = 0;
    DBCOLUMNINFO *cols = nullptr;
    OLECHAR *names = nullptr;
    check(info->GetColumnInfo(&n, &cols, &names), DBGW_COM_E_BACKEND, L"GetColumnInfo");
    check(rowset_->QueryInterface(__uuidof(IAccessor), accessor_.void_out()), DBGW_COM_E_BACKEND, L"IAccessor");
    try {
        for (DBORDINAL i = 0; i < n; ++i) {
            const DBCOLUMNINFO &ci = cols[i];
            if (ci.iOrdinal == 0) continue;  // bookmark column
            Column c;
            if (ci.pwszName) c.name = ci.pwszName;
            c.native_type = (int32_t)ci.wType;
            c.family = family_for_type(c.native_type);
            c.size = (uint64_t)ci.ulColumnSize;
            c.scale = ci.bScale == (BYTE)~0 ? 0 : (int16_t)ci.bScale;
            c.nullable = (ci.dwFlags & (DBCOLUMNFLAGS_ISNULLABLE | DBCOLUMNFLAGS_MAYBENULL)) ? 1 : 0;
            columns.push_back(c);

            const DBTYPE t = fetch_type(c.family);
            DBBINDING b = binding(ci.iOrdinal, t, DBPARAMIO_NOTPARAM, 0);
            HACCESSOR h = 0;
            DBBINDSTATUS st = DBBINDSTATUS_OK;
            check(accessor_->CreateAccessor(DBACCESSOR_ROWDATA, 1, &b, sizeof(Slot), &h, &st), DBGW_COM_E_BACKEND,
                  L"CreateAccessor");
            accessors_.push_back(h);
            types_.push_back(t);
            ordinals_.push_back(ci.iOrdinal);
        }
    } catch (...) {
        CoTaskMemFree(cols);
        CoTaskMemFree(names);
        throw;
    }
    CoTaskMemFree(cols);
    CoTaskMemFree(names);
}

OleDbCursor::~OleDbCursor() {
    if (have_row_ && rowset_) rowset_->ReleaseRows(1, &row_, nullptr, nullptr, nullptr);
    if (accessor_) {
        for (HACCESSOR h : accessors_) accessor_->ReleaseAccessor(h, nullptr);
    }
}

void OleDbCursor::read(size_t i, Cell &out, int64_t max_cell) {
    out = Cell();
    Slot s;
    memset(&s, 0, sizeof(s));
    const DBTYPE t = types_[i];
    const HRESULT hr = rowset_->GetData(row_, accessors_[i], &s);
    if (FAILED(hr) && s.status != DBSTATUS_S_ISNULL) {
        if (s.status == DBSTATUS_E_CANTCONVERTVALUE || s.status == DBSTATUS_E_DATAOVERFLOW ||
            s.status == DBSTATUS_E_SIGNMISMATCH) {
            fail(DBGW_COM_E_CONVERSION, L"cannot convert column \"" + columns[i].name + L"\" (status " +
                                            std::to_wstring((unsigned long)s.status) + L")");
        }
        throw_oledb(hr, DBGW_COM_E_BACKEND, L"GetData");
    }
    if (s.status == DBSTATUS_S_ISNULL) {
        if (t == DBTYPE_VARIANT) VariantClear(&s.v.var);
        out.kind = DBGW_CELL_NULL;
        return;
    }
    if (s.status != DBSTATUS_S_OK) {
        if (t & DBTYPE_BYREF) CoTaskMemFree(s.v.ptr);
        if (t == DBTYPE_VARIANT) VariantClear(&s.v.var);
        fail(DBGW_COM_E_CONVERSION, L"cannot read column \"" + columns[i].name + L"\" (status " +
                                        std::to_wstring((unsigned long)s.status) + L")");
    }
    switch (t) {
        case DBTYPE_VARIANT:
            try {
                variant_to_cell(s.v.var, columns[i].family, max_cell, out);
            } catch (...) {
                VariantClear(&s.v.var);
                throw;
            }
            VariantClear(&s.v.var);
            return;
        case DBTYPE_WSTR | DBTYPE_BYREF: {
            std::unique_ptr<void, decltype(&CoTaskMemFree)> owned(s.v.ptr, &CoTaskMemFree);
            check_cell_size((int64_t)s.len, max_cell);
            out.kind = columns[i].family == DBGW_CELL_DECIMAL ? DBGW_CELL_DECIMAL : DBGW_CELL_TEXT;
            out.text.assign((const wchar_t *)s.v.ptr, (size_t)(s.len / sizeof(wchar_t)));
            if (out.kind == DBGW_CELL_DECIMAL) out.text = normalize_decimal(out.text);
            return;
        }
        case DBTYPE_BYTES | DBTYPE_BYREF: {
            std::unique_ptr<void, decltype(&CoTaskMemFree)> owned(s.v.ptr, &CoTaskMemFree);
            check_cell_size((int64_t)s.len, max_cell);
            out.kind = DBGW_CELL_BYTES;
            const uint8_t *p = (const uint8_t *)s.v.ptr;
            out.bytes.assign(p, p + (size_t)s.len);
            return;
        }
        case DBTYPE_DBDATE:
            out.kind = DBGW_CELL_DATE;
            out.parts[0] = s.v.date.year;
            out.parts[1] = s.v.date.month;
            out.parts[2] = s.v.date.day;
            return;
        case DBTYPE_DBTIME:
            out.kind = DBGW_CELL_TIME;
            out.parts[3] = s.v.time.hour;
            out.parts[4] = s.v.time.minute;
            out.parts[5] = s.v.time.second;
            return;
        case DBTYPE_DBTIMESTAMP:
            out.kind = columns[i].family == DBGW_CELL_DATE ? DBGW_CELL_DATE : DBGW_CELL_TIMESTAMP;
            out.parts[0] = s.v.ts.year;
            out.parts[1] = s.v.ts.month;
            out.parts[2] = s.v.ts.day;
            out.parts[3] = s.v.ts.hour;
            out.parts[4] = s.v.ts.minute;
            out.parts[5] = s.v.ts.second;
            out.parts[6] = (int32_t)s.v.ts.fraction;
            return;
        default:
            fail(DBGW_COM_E_INTERNAL, L"unexpected fetch type");
    }
}

bool OleDbCursor::next(std::vector<Cell> &row, int64_t max_cell) {
    if (!rowset_ || end_) return false;
    if (have_row_) {
        rowset_->ReleaseRows(1, &row_, nullptr, nullptr, nullptr);
        have_row_ = false;
    }
    DBCOUNTITEM got = 0;
    HROW *rows = &row_;
    const HRESULT hr = rowset_->GetNextRows(DB_NULL_HCHAPTER, 0, 1, &got, &rows);
    if (FAILED(hr)) throw_oledb(hr, DBGW_COM_E_BACKEND, L"GetNextRows");
    if (got == 0) {
        end_ = true;
        return false;
    }
    have_row_ = true;
    row.resize(columns.size());
    for (size_t i = 0; i < columns.size(); ++i) read(i, row[i], max_cell);
    return true;
}

class OleDbConnection : public Connection {
public:
    OleDbConnection() : Connection(COINIT_MULTITHREADED) {}

    void open(const std::wstring &cs, int32_t login_timeout, int32_t command_timeout) override {
        command_timeout_ = command_timeout;
        Ptr<IDataInitialize> init;
        HRESULT hr = CoCreateInstance(__uuidof(MSDAINITIALIZE), nullptr, CLSCTX_INPROC_SERVER, __uuidof(IDataInitialize),
                                      init.void_out());
        if (FAILED(hr)) fail(DBGW_COM_E_UNAVAILABLE, L"OLE DB service components are not available: " + hresult_text(hr));
        check(init->GetDataSource(nullptr, CLSCTX_INPROC_SERVER, const_cast<LPWSTR>(cs.c_str()), __uuidof(IDBInitialize),
                                  (IUnknown **)source_.void_out()),
              DBGW_COM_E_CONNECT, L"GetDataSource");
        if (login_timeout >= 0) {
            Ptr<IDBProperties> props;
            if (SUCCEEDED(source_->QueryInterface(__uuidof(IDBProperties), props.void_out())) && props) {
                DBPROP p{};
                p.dwPropertyID = DBPROP_INIT_TIMEOUT;
                p.dwOptions = DBPROPOPTIONS_OPTIONAL;
                p.colid = DB_NULLID;
                VariantInit(&p.vValue);
                p.vValue.vt = VT_I4;
                p.vValue.lVal = login_timeout;
                DBPROPSET set{&p, 1, DBPROPSET_DBINIT};
                props->SetProperties(1, &set);  // optional: providers may ignore it
            }
        }
        check(source_->Initialize(), DBGW_COM_E_CONNECT, L"Initialize");
        initialized_ = true;
        Ptr<IDBCreateSession> cs_factory;
        check(source_->QueryInterface(__uuidof(IDBCreateSession), cs_factory.void_out()), DBGW_COM_E_CONNECT,
              L"IDBCreateSession");
        check(cs_factory->CreateSession(nullptr, __uuidof(IDBCreateCommand), (IUnknown **)session_.void_out()),
              DBGW_COM_E_CONNECT, L"CreateSession");
    }

    void close() override {
        session_.reset();
        if (source_ && initialized_) source_->Uninitialize();
        source_.reset();
        initialized_ = false;
    }

    std::wstring info_property(DBPROPID id) {
        Ptr<IDBProperties> props;
        if (!source_ || FAILED(source_->QueryInterface(__uuidof(IDBProperties), props.void_out())) || !props) {
            return std::wstring();
        }
        DBPROPID ids[1] = {id};
        DBPROPIDSET idset{ids, 1, DBPROPSET_DATASOURCEINFO};
        ULONG nsets = 0;
        DBPROPSET *sets = nullptr;
        std::wstring r;
        if (SUCCEEDED(props->GetProperties(1, &idset, &nsets, &sets)) && sets) {
            if (nsets && sets[0].cProperties && sets[0].rgProperties[0].dwStatus == DBPROPSTATUS_OK &&
                sets[0].rgProperties[0].vValue.vt == VT_BSTR) {
                r = bstr_text(sets[0].rgProperties[0].vValue.bstrVal);
            }
            for (ULONG i = 0; i < nsets; ++i) {
                for (ULONG j = 0; j < sets[i].cProperties; ++j) VariantClear(&sets[i].rgProperties[j].vValue);
                CoTaskMemFree(sets[i].rgProperties);
            }
            CoTaskMemFree(sets);
        }
        return r;
    }

    std::wstring dbms_name() override {
        std::wstring n = info_property(DBPROP_DBMSNAME);
        const std::wstring v = info_property(DBPROP_DBMSVER);
        if (!n.empty() && !v.empty()) n += L" " + v;
        return n;
    }

    std::wstring provider_name() override {
        std::wstring n = info_property(DBPROP_PROVIDERFRIENDLYNAME);
        if (n.empty()) n = info_property(DBPROP_PROVIDERNAME);
        return n;
    }

    // A prepared command with its parameter accessor and buffer.
    struct Prepared {
        Ptr<ICommandText> cmd;
        Ptr<IAccessor> accessor;
        HACCESSOR haccessor = 0;
        std::vector<Slot> slots;
        std::vector<std::wstring> texts;
        DBPARAMS params{};
        ~Prepared() {
            if (accessor && haccessor) accessor->ReleaseAccessor(haccessor, nullptr);
        }
    };

    void prepare(Prepared &p, const std::wstring &sql, const DbgwComParam *params, int32_t n, int32_t timeout) {
        check(session_->CreateCommand(nullptr, __uuidof(ICommandText), (IUnknown **)p.cmd.void_out()), DBGW_COM_E_BACKEND,
              L"CreateCommand");
        check(p.cmd->SetCommandText(DBGUID_DEFAULT, sql.c_str()), DBGW_COM_E_BACKEND, L"SetCommandText");

        const int32_t t = timeout >= 0 ? timeout : command_timeout_;
        if (t >= 0) {
            Ptr<ICommandProperties> props;
            if (SUCCEEDED(p.cmd->QueryInterface(__uuidof(ICommandProperties), props.void_out())) && props) {
                DBPROP prop{};
                prop.dwPropertyID = DBPROP_COMMANDTIMEOUT;
                prop.dwOptions = DBPROPOPTIONS_OPTIONAL;
                prop.colid = DB_NULLID;
                VariantInit(&prop.vValue);
                prop.vValue.vt = VT_I4;
                prop.vValue.lVal = t;
                DBPROPSET set{&prop, 1, DBPROPSET_ROWSET};
                props->SetProperties(1, &set);
            }
        }
        if (n <= 0) return;

        std::vector<DB_UPARAMS> ordinals((size_t)n);
        std::vector<DBPARAMBINDINFO> infos((size_t)n);
        std::vector<DBBINDING> bindings((size_t)n);
        p.slots.assign((size_t)n, Slot());
        memset(p.slots.data(), 0, p.slots.size() * sizeof(Slot));
        p.texts.resize((size_t)n);
        for (int32_t i = 0; i < n; ++i) {
            const DbgwComParam &in = params[i];
            Slot &s = p.slots[(size_t)i];
            DBPARAMBINDINFO &info = infos[(size_t)i];
            DBTYPE type = DBTYPE_WSTR | DBTYPE_BYREF;
            info.pwszName = nullptr;
            info.dwFlags = DBPARAMFLAGS_ISINPUT | DBPARAMFLAGS_ISNULLABLE;
            info.ulParamSize = ~(DBLENGTH)0;
            switch (in.type) {
                case DBGW_PARAM_TEXT:
                    info.pwszDataSourceType = (WCHAR *)(in.text_len > 4000 ? L"DBTYPE_WLONGVARCHAR" : L"DBTYPE_WVARCHAR");
                    info.ulParamSize = (DBLENGTH)std::max<int64_t>(in.text_len, 1);
                    p.texts[(size_t)i].assign((const wchar_t *)in.text, (size_t)std::max<int64_t>(in.text_len, 0));
                    s.v.ptr = (void *)p.texts[(size_t)i].c_str();
                    s.len = (DBLENGTH)(p.texts[(size_t)i].size() * sizeof(wchar_t));
                    break;
                case DBGW_PARAM_I16:
                    info.pwszDataSourceType = (WCHAR *)L"DBTYPE_I2";
                    type = DBTYPE_I2;
                    s.v.i2 = (int16_t)in.i;
                    break;
                case DBGW_PARAM_I32:
                    info.pwszDataSourceType = (WCHAR *)L"DBTYPE_I4";
                    type = DBTYPE_I4;
                    s.v.i4 = (int32_t)in.i;
                    break;
                case DBGW_PARAM_REAL:
                    info.pwszDataSourceType = (WCHAR *)L"DBTYPE_R8";
                    type = DBTYPE_R8;
                    s.v.r8 = in.f;
                    break;
                case DBGW_PARAM_DATE:
                    info.pwszDataSourceType = (WCHAR *)L"DBTYPE_DBDATE";
                    type = DBTYPE_DBDATE;
                    s.v.date.year = (SHORT)in.year;
                    s.v.date.month = (USHORT)in.month;
                    s.v.date.day = (USHORT)in.day;
                    break;
                case DBGW_PARAM_BYTES:
                    info.pwszDataSourceType =
                        (WCHAR *)(in.bytes_len > 8000 ? L"DBTYPE_LONGVARBINARY" : L"DBTYPE_VARBINARY");
                    info.ulParamSize = (DBLENGTH)std::max<int64_t>(in.bytes_len, 1);
                    type = DBTYPE_BYTES | DBTYPE_BYREF;
                    s.v.ptr = (void *)(in.bytes ? in.bytes : (const uint8_t *)"");
                    s.len = (DBLENGTH)std::max<int64_t>(in.bytes_len, 0);
                    break;
                default:
                    fail(DBGW_COM_E_INTERNAL, L"unknown parameter type");
            }
            s.status = in.is_null ? DBSTATUS_S_ISNULL : DBSTATUS_S_OK;
            ordinals[(size_t)i] = (DB_UPARAMS)(i + 1);
            bindings[(size_t)i] = binding((DBORDINAL)(i + 1), type, DBPARAMIO_INPUT, (size_t)i * sizeof(Slot));
        }

        Ptr<ICommandWithParameters> cwp;
        check(p.cmd->QueryInterface(__uuidof(ICommandWithParameters), cwp.void_out()), DBGW_COM_E_UNSUPPORTED,
              L"the provider does not support parameters");
        check(cwp->SetParameterInfo((DB_UPARAMS)n, ordinals.data(), infos.data()), DBGW_COM_E_BACKEND,
              L"SetParameterInfo");
        check(p.cmd->QueryInterface(__uuidof(IAccessor), p.accessor.void_out()), DBGW_COM_E_BACKEND, L"IAccessor");
        std::vector<DBBINDSTATUS> status((size_t)n);
        check(p.accessor->CreateAccessor(DBACCESSOR_PARAMETERDATA, (DBCOUNTITEM)n, bindings.data(),
                                         (DBLENGTH)(n * sizeof(Slot)), &p.haccessor, status.data()),
              DBGW_COM_E_BACKEND, L"CreateAccessor");
        p.params.pData = p.slots.data();
        p.params.cParamSets = 1;
        p.params.hAccessor = p.haccessor;
    }

    // Runs `cmd` with the running command published for cancel().
    HRESULT execute(Prepared &p, REFIID riid, DBROWCOUNT *affected, IUnknown **result) {
        Ptr<ICommand> c;
        check(p.cmd->QueryInterface(__uuidof(ICommand), c.void_out()), DBGW_COM_E_BACKEND, L"ICommand");
        {
            std::lock_guard<std::mutex> l(running_mutex_);
            running_ = c.get();
            running_->AddRef();
        }
        const HRESULT hr = c->Execute(nullptr, riid, p.params.cParamSets ? &p.params : nullptr, affected, result);
        {
            std::lock_guard<std::mutex> l(running_mutex_);
            running_->Release();
            running_ = nullptr;
        }
        return hr;
    }

    int64_t exec(const std::wstring &sql, const DbgwComParam *params, int32_t n, int32_t timeout) override {
        Prepared p;
        prepare(p, sql, params, n, timeout);
        DBROWCOUNT affected = DB_COUNTUNAVAILABLE;
        const HRESULT hr = execute(p, IID_NULL, &affected, nullptr);
        if (FAILED(hr)) throw_oledb(hr, DBGW_COM_E_BACKEND, L"Execute");
        return affected < 0 ? -1 : (int64_t)affected;
    }

    Cursor *query(const std::wstring &sql, const DbgwComParam *params, int32_t n, int32_t timeout) override {
        Prepared p;
        prepare(p, sql, params, n, timeout);
        DBROWCOUNT affected = DB_COUNTUNAVAILABLE;
        Ptr<IRowset> rowset;
        const HRESULT hr = execute(p, __uuidof(IRowset), &affected, (IUnknown **)rowset.void_out());
        if (FAILED(hr)) throw_oledb(hr, DBGW_COM_E_BACKEND, L"Execute");
        return new OleDbCursor(rowset.get());
    }

    void reset() override {
        Ptr<ITransaction> tx;
        if (session_ && SUCCEEDED(session_->QueryInterface(__uuidof(ITransaction), tx.void_out())) && tx) {
            tx->Abort(nullptr, FALSE, FALSE);  // XACT_E_NOTRANSACTION when none is active
        }
    }

    bool cancel() override {
        ICommand *c = nullptr;
        {
            std::lock_guard<std::mutex> l(running_mutex_);
            c = running_;
            if (c) c->AddRef();
        }
        if (!c) return false;
        const HRESULT hr = c->Cancel();
        c->Release();
        return SUCCEEDED(hr);
    }

    bool can_cancel() override { return true; }

private:
    Ptr<IDBInitialize> source_;
    Ptr<IDBCreateCommand> session_;
    bool initialized_ = false;
    int32_t command_timeout_ = -1;
    std::mutex running_mutex_;
    ICommand *running_ = nullptr;
};

}  // namespace

Connection *new_oledb_connection() {
    return new OleDbConnection();
}

void check_oledb() {
    Ptr<IDataInitialize> init;
    const HRESULT hr =
        CoCreateInstance(__uuidof(MSDAINITIALIZE), nullptr, CLSCTX_INPROC_SERVER, __uuidof(IDataInitialize), init.void_out());
    if (FAILED(hr)) fail(DBGW_COM_E_UNAVAILABLE, L"OLE DB service components are not available: " + hresult_text(hr));
}

}  // namespace dbgw
