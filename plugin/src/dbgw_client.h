/*
 * C interface of the Rust client library (crates/dbgw-client/src/ffi.rs).
 * Keep in sync with that file; tests/c-abi/smoke.c exercises it.
 *
 * Strings are UTF-16 code units (PA_Unichar), pointer + length, no terminator.
 * `proc` is the calling 4D process number (per-process error state).
 * Buffers returned in DbgwU16 / DbgwBytes are owned by the library: release
 * them with dbgw_free_u16 / dbgw_free_bytes.
 * Getters return 1 and fill *out on success; on failure they return 0, leave
 * *out untouched and record the error (DBGateway_ErrorCode).
 */
#ifndef DBGW_CLIENT_H
#define DBGW_CLIENT_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct { uint16_t *ptr; size_t len; } DbgwU16;
typedef struct { uint8_t *ptr; size_t len; } DbgwBytes;
typedef struct { int16_t day; int16_t month; int16_t year; } DbgwDate;

void dbgw_free_u16(DbgwU16 b);
void dbgw_free_bytes(DbgwBytes b);

int32_t dbgw_connect(int32_t proc, const uint16_t *host, size_t host_len, const uint16_t *cs, size_t cs_len);
void    dbgw_close(int32_t proc, int32_t conn);
int32_t dbgw_error_code(int32_t proc, int32_t conn);
DbgwU16 dbgw_error_string(int32_t proc, int32_t conn);

int32_t dbgw_select(int32_t proc, int32_t conn, const uint16_t *sql, size_t len);
void    dbgw_execute(int32_t proc, int32_t conn, const uint16_t *sql, size_t len);
int32_t dbgw_field_count(int32_t proc, int32_t sel);
int32_t dbgw_field_name(int32_t proc, int32_t sel, int32_t idx, DbgwU16 *out);
int32_t dbgw_next_row(int32_t proc, int32_t sel);
void    dbgw_close_select(int32_t proc, int32_t sel);

int32_t dbgw_get_text(int32_t proc, int32_t sel, int32_t idx, DbgwU16 *out);
int32_t dbgw_get_integer(int32_t proc, int32_t sel, int32_t idx, int16_t *out);
int32_t dbgw_get_longint(int32_t proc, int32_t sel, int32_t idx, int32_t *out);
int32_t dbgw_get_real(int32_t proc, int32_t sel, int32_t idx, double *out);
int32_t dbgw_get_date(int32_t proc, int32_t sel, int32_t idx, DbgwDate *out);
int32_t dbgw_get_time(int32_t proc, int32_t sel, int32_t idx, int32_t *out);
int32_t dbgw_get_blob(int32_t proc, int32_t sel, int32_t idx, DbgwBytes *out);
int32_t dbgw_get_picture(int32_t proc, int32_t sel, int32_t idx, DbgwBytes *out);
void    dbgw_set_selection_error(int32_t proc, int32_t sel, int32_t code, const uint16_t *msg, size_t len);

void dbgw_add_text(int32_t proc, int32_t conn, int32_t tag, const uint16_t *v, size_t len, int32_t is_string);
void dbgw_add_integer(int32_t proc, int32_t conn, int32_t tag, int32_t v);
void dbgw_add_longint(int32_t proc, int32_t conn, int32_t tag, int32_t v);
void dbgw_add_real(int32_t proc, int32_t conn, int32_t tag, double v);
void dbgw_add_date(int32_t proc, int32_t conn, int32_t tag, int16_t day, int16_t month, int16_t year);
void dbgw_add_bytes(int32_t proc, int32_t conn, int32_t tag, const uint8_t *data, size_t len, int32_t is_picture);

void dbgw_process_ended(int32_t proc);
void dbgw_shutdown(void);

/* Error codes (crates/dbgw-protocol/src/errors.rs) used by the plugin layer. */
#define DBGW_ERR_CONVERSION 1012
#define DBGW_ERR_INTERNAL   1022

#ifdef __cplusplus
}
#endif

#endif
