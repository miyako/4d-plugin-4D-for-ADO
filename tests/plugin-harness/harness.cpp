/*
 * Drives PluginMain exactly as 4D would (selector + parameter slots) and
 * checks the marshaling of every command. Usage: harness HOST CONNSTR
 */
#include "mock_4d.h"
#include <codecvt>
#include <cstdio>
#include <cstring>
#include <locale>

static int failures = 0;
#define CHECK(c)                                                                       \
    do {                                                                               \
        if (!(c)) {                                                                    \
            fprintf(stderr, "FAIL %s:%d: %s\n", __FILE__, __LINE__, #c);               \
            ++failures;                                                                \
        }                                                                              \
    } while (0)

static std::u16string u(const char *utf8) {
    std::wstring_convert<std::codecvt_utf8_utf16<char16_t>, char16_t> cv;
    return cv.from_bytes(utf8);
}
static std::string u8(const std::u16string &s) {
    std::wstring_convert<std::codecvt_utf8_utf16<char16_t>, char16_t> cv;
    return cv.to_bytes(s);
}

/* One 4D argument slot. */
struct Arg {
    PA_long32 l = 0;
    short i = 0;
    double r = 0;
    PA_Date d{0, 0, 0};
    PA_Unistring t{0, nullptr, 0, 0};
    PA_Handle blob = nullptr;
    PA_Picture pict = nullptr;
    void *slot = nullptr;
};

enum T { L, I, R, D, TX, O, P, H };

struct Call {
    std::vector<Arg> args;
    std::vector<void *> slots;
    MockResult result;
    PluginBlock block{};

    Call(std::initializer_list<T> kinds) : args(kinds.size()) {
        size_t n = 0;
        for (T k : kinds) {
            Arg &a = args[n++];
            switch (k) {
                case L: case H: a.slot = &a.l; break;
                case I: a.slot = &a.i; break;
                case R: a.slot = &a.r; break;
                case D: a.slot = &a.d; break;
                case TX: a.slot = &a.t; break;
                case O: a.slot = &a.blob; break;
                case P: a.slot = &a.pict; break;
            }
            slots.push_back(a.slot);
        }
        block.fParameters = slots.data();
        block.fResult = &result;
    }
    Arg &operator[](size_t i) { return args[i]; }
    void run(int selector) { PluginMain(selector, &block); }
};

static PA_long32 err(PA_long32 conn) {
    Call c({L});
    c[0].l = conn;
    c.run(3);
    return c.result.longint;
}
static std::string errs(PA_long32 conn) {
    Call c({L});
    c[0].l = conn;
    c.run(4);
    return u8(c.result.text);
}
static void exec(PA_long32 conn, const char *sql) {
    Call c({L, TX});
    c[0].l = conn;
    set_u16(c[1].t, u(sql));
    c.run(6);
}
static PA_long32 sel(PA_long32 conn, const char *sql) {
    Call c({L, TX});
    c[0].l = conn;
    set_u16(c[1].t, u(sql));
    c.run(5);
    return c.result.longint;
}
static PA_long32 next(PA_long32 s) {
    Call c({L});
    c[0].l = s;
    c.run(9);
    return c.result.longint;
}

int main(int argc, char **argv) {
    if (argc < 3) {
        fprintf(stderr, "usage: harness HOST CONNSTR\n");
        return 2;
    }
    PluginMain(kInitPlugin, nullptr);

    Call connect({TX, TX});
    set_u16(connect[0].t, u(argv[1]));
    set_u16(connect[1].t, u(argv[2]));
    connect.run(1);
    PA_long32 conn = connect.result.longint;
    if (conn == 0) {
        fprintf(stderr, "connect failed: %s\n", errs(0).c_str());
        return 1;
    }
    if (argc > 3 && strcmp(argv[3], "unicode") == 0) {
        /* Needs a Unicode (W) ODBC driver: supplementary plane in names and values. */
        PA_long32 s2 = sel(conn, "SELECT '日本語 😀' AS \"列\"");
        CHECK(s2 != 0);
        { Call c({L, L, TX}); c[0].l = s2; c[1].l = 0; c.run(8); CHECK(to_u16(c[2].t) == u("列")); }
        CHECK(next(s2) == 1);
        { Call c({L, L, TX}); c[0].l = s2; c[1].l = 0; c.run(11); CHECK(to_u16(c[2].t) == u("日本語 😀")); }
        { Call c({L}); c[0].l = conn; c.run(2); }
        PluginMain(kDeinitPlugin, nullptr);
        if (failures) return 1;
        printf("plugin harness (unicode): all checks passed\n");
        return 0;
    }
    exec(conn, "CREATE TABLE h (i INTEGER, n TEXT, r REAL, d DATE, b BLOB, p BLOB)");
    CHECK(err(conn) == 0);

    /* Every parameter command. */
    { Call c({L, L, I}); c[0].l = conn; c[1].l = 1; c[2].i = -123; c.run(22); }
    { Call c({L, L, TX}); c[0].l = conn; c[1].l = 2; set_u16(c[2].t, u("it's")); c.run(20); }
    { Call c({L, L, R}); c[0].l = conn; c[1].l = 3; c[2].r = 3.25; c.run(24); }
    { Call c({L, L, D}); c[0].l = conn; c[1].l = 4; c[2].d = {29, 2, 2024}; c.run(25); }
    {
        Call c({L, L, O}); c[0].l = conn; c[1].l = 5;
        c[2].blob = PA_NewHandle(4); memcpy(*c[2].blob, "\0\1\2\0", 4);
        c.run(27);
        PA_DisposeHandle(c[2].blob);
    }
    {
        Call c({L, L, P}); c[0].l = conn; c[1].l = 6;
        unsigned char png[] = {0x89, 'P', 'N', 'G', 0, 1, 2};
        c[2].pict = PA_CreatePicture(png, sizeof png);
        c.run(26);
        PA_DisposePicture(c[2].pict);
    }
    CHECK(err(conn) == 0);
    exec(conn, "INSERT INTO h VALUES (%1, %2, %3, %4, %5, %6)");
    CHECK(err(conn) == 0);
    { Call c({L, L, L}); c[0].l = conn; c[1].l = 1; c[2].l = 70000; c.run(23); }
    { Call c({L, L, TX}); c[0].l = conn; c[1].l = 2; set_u16(c[2].t, u("second")); c.run(21); }
    exec(conn, "INSERT INTO h (i, n, b) VALUES (%1, %2, x'')");
    CHECK(err(conn) == 0);

    PA_long32 s = sel(conn, "SELECT i, n, r, d, b, p, '12:00:05', 'notapicture' FROM h ORDER BY i");
    CHECK(s != 0);
    { Call c({L}); c[0].l = s; c.run(7); CHECK(c.result.longint == 8); }
    { Call c({L, L, TX}); c[0].l = s; c[1].l = 1; c.run(8); CHECK(to_u16(c[2].t) == u"n"); }
    CHECK(next(s) == 1);
    { Call c({L, L, I}); c[0].l = s; c[1].l = 0; c.run(13); CHECK(c[2].i == -123); }
    { Call c({L, L, TX}); c[0].l = s; c[1].l = 1; c.run(11); CHECK(to_u16(c[2].t) == u"it's"); }
    { Call c({L, L, TX}); c[0].l = s; c[1].l = 1; c.run(12); CHECK(to_u16(c[2].t) == u"it's"); }
    { Call c({L, L, R}); c[0].l = s; c[1].l = 2; c.run(14); CHECK(c[2].r == 3.25); }
    { Call c({L, L, L}); c[0].l = s; c[1].l = 0; c.run(15); CHECK(c[2].l == -123); }
    { Call c({L, L, D}); c[0].l = s; c[1].l = 3; c.run(18); CHECK(c[2].d.fDay == 29 && c[2].d.fMonth == 2 && c[2].d.fYear == 2024); }
    { Call c({L, L, H}); c[0].l = s; c[1].l = 6; c.run(19); CHECK(c[2].l == 12 * 3600 + 5); }
    {
        Call c({L, L, O}); c[0].l = s; c[1].l = 4; c.run(17);
        CHECK(c[2].blob && PA_GetHandleSize(c[2].blob) == 4 && memcmp(*c[2].blob, "\0\1\2\0", 4) == 0);
        PA_DisposeHandle(c[2].blob);
    }
    {
        Call c({L, L, P}); c[0].l = s; c[1].l = 5; c.run(16);
        MockPicture *mp = (MockPicture *)c[2].pict;
        CHECK(mp && mp->bytes.size() == 7 && mp->bytes[0] == 0x89);
        PA_DisposePicture(c[2].pict);
    }
    CHECK(err(conn) == 0);
    {
        /* Not a picture: error recorded, destination unchanged. */
        Call c({L, L, P}); c[0].l = s; c[1].l = 7; c.run(16);
        CHECK(c[2].pict == nullptr);
        CHECK(err(conn) == 1012);
    }
    {
        /* Failed getter leaves the caller's variable unchanged. */
        Call c({L, L, L}); c[0].l = s; c[1].l = 99; c[2].l = 4242; c.run(15);
        CHECK(c[2].l == 4242);
        CHECK(err(conn) == 1011);
        Call b({L, L, O}); b[0].l = s; b[1].l = 0; b[2].blob = PA_NewHandle(1); **b[2].blob = 'X';
        b.run(17); /* Integer -> Blob is a conversion error */
        CHECK(PA_GetHandleSize(b[2].blob) == 1 && **b[2].blob == 'X');
        PA_DisposeHandle(b[2].blob);
    }
    CHECK(next(s) == 1);
    { Call c({L, L, TX}); c[0].l = s; c[1].l = 1; c.run(12); CHECK(to_u16(c[2].t) == u"second"); }
    {
        /* Empty blob value: BLOB is cleared (null handle). */
        Call c({L, L, O}); c[0].l = s; c[1].l = 4; c[2].blob = nullptr; c.run(17);
        CHECK(c[2].blob == nullptr);
        CHECK(err(conn) == 0);
    }
    CHECK(next(s) == 0);
    { Call c({L}); c[0].l = s; c.run(10); }
    CHECK(err(conn) == 0);

    /* Invalid handles. */
    CHECK(next(123) == 0);
    CHECK(err(0) == 1002);
    { Call c({L}); c[0].l = conn; c.run(2); }
    { Call c({L}); c[0].l = conn; c.run(2); }
    CHECK(err(0) == 1001);

    /* Process end and plugin unload. */
    PluginMain(kCloseProcess, nullptr);
    PluginMain(kDeinitPlugin, nullptr);
    if (failures) {
        fprintf(stderr, "%d failure(s)\n", failures);
        return 1;
    }
    printf("plugin harness: all checks passed\n");
    return 0;
}
