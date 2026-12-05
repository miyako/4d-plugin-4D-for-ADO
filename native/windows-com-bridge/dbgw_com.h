/*
 * C interface between the DBGateway service (Rust) and its Windows COM
 * backends: ADO (ado.cpp) and OLE DB (oledb.cpp). Both adapters implement the
 * same functions; `kind` selects one when a connection is opened.
 *
 * Threading: every connection owns one worker thread on which all of its COM
 * objects are created and used (single-threaded apartment for ADO, whose
 * classes are registered "Apartment"; multithreaded apartment for OLE DB).
 * The functions below may be called from any thread; they forward the work
 * to the connection's worker and wait. dbgw_com_cancel is the exception: it
 * runs on the caller's thread while the worker is busy.
 *
 * Strings are UTF-16 code units with explicit lengths (no terminator
 * needed). Every string, cell and error returned to the caller is owned by
 * the caller and released with the matching dbgw_com_free_* function.
 * No function lets a C++ exception escape.
 */
#ifndef DBGW_COM_H
#define DBGW_COM_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

enum { DBGW_COM_ADO = 1, DBGW_COM_OLEDB = 2 };

/* Error codes are the DBGateway protocol codes (protocol/specification.md §7). */
enum {
    DBGW_COM_E_UNSUPPORTED = 1018,
    DBGW_COM_E_BACKEND = 1019,
    DBGW_COM_E_CONNECT = 1020,
    DBGW_COM_E_CANCELLED = 1021,
    DBGW_COM_E_INTERNAL = 1022,
    DBGW_COM_E_UNAVAILABLE = 1025,
    DBGW_COM_E_TIMEOUT = 1006,
    DBGW_COM_E_CONVERSION = 1012,
    DBGW_COM_E_LIMIT = 1017
};

typedef struct {
    int32_t code;          /* 0 when there is no error */
    uint16_t *message;     /* provider text, may be NULL */
    int32_t message_len;
    uint16_t *sqlstate;    /* SQLSTATE or "0x8004xxxx" HRESULT, may be NULL */
    int32_t sqlstate_len;
    int64_t native;        /* provider native error */
    int32_t has_native;
} DbgwComError;

/* Column families and cell kinds share one numbering. */
enum {
    DBGW_CELL_NULL = 0,
    DBGW_CELL_BOOL = 1,
    DBGW_CELL_INT = 2,
    DBGW_CELL_DECIMAL = 3,  /* exact text in `text` */
    DBGW_CELL_FLOAT = 4,
    DBGW_CELL_TEXT = 5,
    DBGW_CELL_DATE = 6,     /* parts[0..3] = year, month, day */
    DBGW_CELL_TIME = 7,     /* parts[3..7] = hour, minute, second, nanosecond */
    DBGW_CELL_TIMESTAMP = 8,/* parts[0..7] */
    DBGW_CELL_BYTES = 9
};

typedef struct {
    int32_t kind;
    int32_t parts[7];
    int64_t i;
    double f;
    uint16_t *text;
    int64_t text_len;
    uint8_t *bytes;
    int64_t bytes_len;
} DbgwComCell;

typedef struct {
    uint16_t *name;
    int32_t name_len;
    int32_t family;         /* DBGW_CELL_* */
    int32_t native_type;    /* ADO DataTypeEnum / OLE DB DBTYPE (same numbering) */
    uint64_t size;
    int16_t scale;
    int32_t nullable;       /* -1 unknown, 0 no, 1 yes */
} DbgwComColumn;

enum {
    DBGW_PARAM_TEXT = 1,
    DBGW_PARAM_I16 = 2,
    DBGW_PARAM_I32 = 3,
    DBGW_PARAM_REAL = 4,
    DBGW_PARAM_DATE = 5,
    DBGW_PARAM_BYTES = 6
};

typedef struct {
    int32_t type;           /* DBGW_PARAM_* */
    int32_t is_null;
    int64_t i;
    double f;
    int32_t year, month, day;
    const uint16_t *text;
    int64_t text_len;
    const uint8_t *bytes;
    int64_t bytes_len;
} DbgwComParam;

/* 1 when the backend can be used on this machine; otherwise 0 and `err`. */
int32_t dbgw_com_check(int32_t kind, DbgwComError *err);

/* Timeouts in seconds; negative = not set. Returns NULL on failure. */
void *dbgw_com_open(int32_t kind, const uint16_t *conn_str, int64_t conn_str_len,
                    int32_t login_timeout, int32_t command_timeout, DbgwComError *err);
void dbgw_com_close(void *conn);

/* DBMS and provider names, NULL when unknown. */
void dbgw_com_info(void *conn, uint16_t **dbms, int32_t *dbms_len, uint16_t **provider,
                   int32_t *provider_len);

/* `sql` uses native `?` markers; params are in marker order.
 * `affected` receives -1 when unknown. Returns 1 on success. */
int32_t dbgw_com_exec(void *conn, const uint16_t *sql, int64_t sql_len, const DbgwComParam *params,
                      int32_t nparams, int32_t timeout, int64_t *affected, DbgwComError *err);

/* Returns a cursor (possibly with zero columns) or NULL on failure. */
void *dbgw_com_query(void *conn, const uint16_t *sql, int64_t sql_len, const DbgwComParam *params,
                     int32_t nparams, int32_t timeout, DbgwComError *err);

/* Column metadata, owned by the cursor. Returns the column count. */
int32_t dbgw_com_columns(void *cursor, const DbgwComColumn **columns);

/* Fills `cells` (one per column). 1 = row, 0 = end, -1 = error.
 * Values longer than `max_cell` bytes fail with DBGW_COM_E_LIMIT. */
int32_t dbgw_com_next(void *cursor, DbgwComCell *cells, int64_t max_cell, DbgwComError *err);
void dbgw_com_free_cells(DbgwComCell *cells, int32_t n);
void dbgw_com_cursor_close(void *cursor);

/* Cancel the statement running on `conn`; safe from any thread.
 * Returns 1 when a cancel request was delivered. */
int32_t dbgw_com_cancel(void *conn);
/* 1 when the backend supports dbgw_com_cancel. */
int32_t dbgw_com_can_cancel(void *conn);

/* Roll back any open transaction before pooling. Returns 1 on success. */
int32_t dbgw_com_reset(void *conn, DbgwComError *err);

void dbgw_com_free_error(DbgwComError *err);
void dbgw_com_free_string(uint16_t *s);

#ifdef __cplusplus
}
#endif

#endif
