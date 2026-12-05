/*
 * Minimal stand-in for the 4D runtime: implements exactly the PA_* calls used
 * by plugin/src/DBGateway-4dplugin.cpp, with the parameter-slot semantics of
 * the SDK (params->fParameters is an array of pointers to the caller's
 * variables). Used only to exercise the plugin's marshaling code on CI
 * machines without 4D; it is not a substitute for tool4d tests.
 */
#include "mock_4d.h"

#include <chrono>
#include <cstdlib>
#include <cstring>
#include <thread>

static PA_ErrorCode gLastError = eER_NoErr;
PA_long32 gMockProcess = 1;

std::u16string to_u16(const PA_Unistring &u) {
    return std::u16string((const char16_t *)u.fString, (size_t)u.fLength);
}

void set_u16(PA_Unistring &u, const std::u16string &s) {
    free(u.fString);
    u.fString = (PA_Unichar *)calloc(s.size() + 1, sizeof(PA_Unichar));
    memcpy(u.fString, s.data(), s.size() * sizeof(PA_Unichar));
    u.fLength = (PA_long32)s.size();
}

static size_t ulen(const PA_Unichar *s) {
    size_t n = 0;
    while (s[n]) ++n;
    return n;
}

extern "C" {
PA_ErrorCode PA_GetLastError() { return gLastError; }
PA_long32 PA_GetCurrentProcessNumber() { return gMockProcess; }
void PA_PutProcessToSleep(PA_long32, PA_long32 ticks) {
    std::this_thread::sleep_for(std::chrono::milliseconds(ticks * 1000 / 60));
}

PA_Unistring *PA_GetStringParameter(PA_PluginParameters p, short i) {
    return ((PA_Unistring **)p->fParameters)[i - 1];
}
PA_Unichar *PA_GetUnistring(PA_Unistring *u) { return u->fString; }
PA_long32 PA_GetUnistringLength(PA_Unistring *u) { return u->fLength; }
void PA_SetUnistring(PA_Unistring *u, PA_Unichar *s) {
    set_u16(*u, std::u16string((const char16_t *)s, ulen(s)));
}
void PA_ReturnString(PA_PluginParameters p, PA_Unichar *s) {
    ((MockResult *)p->fResult)->text = std::u16string((const char16_t *)s, ulen(s));
}
void PA_ReturnLong(PA_PluginParameters p, PA_long32 v) { ((MockResult *)p->fResult)->longint = v; }

PA_long32 PA_GetLongParameter(PA_PluginParameters p, short i) { return *((PA_long32 **)p->fParameters)[i - 1]; }
short PA_GetShortParameter(PA_PluginParameters p, short i) { return *((short **)p->fParameters)[i - 1]; }
double PA_GetDoubleParameter(PA_PluginParameters p, short i) { return *((double **)p->fParameters)[i - 1]; }
void PA_SetLongParameter(PA_PluginParameters p, short i, PA_long32 v) { *((PA_long32 **)p->fParameters)[i - 1] = v; }
void PA_SetShortParameter(PA_PluginParameters p, short i, short v) { *((short **)p->fParameters)[i - 1] = v; }
void PA_SetDoubleParameter(PA_PluginParameters p, short i, double v) { *((double **)p->fParameters)[i - 1] = v; }
void PA_SetTimeParameter(PA_PluginParameters p, short i, PA_long32 v) { *((PA_long32 **)p->fParameters)[i - 1] = v; }
void PA_GetDateParameter(PA_PluginParameters p, short i, short *d, short *m, short *y) {
    PA_Date *dt = ((PA_Date **)p->fParameters)[i - 1];
    *d = dt->fDay;
    *m = dt->fMonth;
    *y = dt->fYear;
}
void PA_SetDateParameter(PA_PluginParameters p, short i, short d, short m, short y) {
    PA_Date *dt = ((PA_Date **)p->fParameters)[i - 1];
    dt->fDay = d;
    dt->fMonth = m;
    dt->fYear = y;
}

/* Handles: char** pointing at a malloc'd block preceded by its size. */
PA_Handle PA_NewHandle(PA_long32 len) {
    gLastError = eER_NoErr;
    char **h = (char **)malloc(sizeof(char *));
    size_t *blk = (size_t *)malloc(sizeof(size_t) + (size_t)len + 1);
    blk[0] = (size_t)len;
    *h = (char *)(blk + 1);
    return h;
}
void PA_DisposeHandle(PA_Handle h) {
    if (!h) return;
    free(((size_t *)*h) - 1);
    free(h);
}
PA_long32 PA_GetHandleSize(PA_Handle h) { return h ? (PA_long32)(((size_t *)*h)[-1]) : 0; }
char PA_SetHandleSize(PA_Handle h, PA_long32 len) {
    size_t *blk = ((size_t *)*h) - 1;
    blk = (size_t *)realloc(blk, sizeof(size_t) + (size_t)len + 1);
    blk[0] = (size_t)len;
    *h = (char *)(blk + 1);
    return 1;
}
char *PA_LockHandle(PA_Handle h) { return *h; }
void PA_UnlockHandle(PA_Handle) {}
PA_Handle PA_GetBlobHandleParameter(PA_PluginParameters p, short i) { return *((PA_Handle **)p->fParameters)[i - 1]; }
void PA_SetBlobHandleParameter(PA_PluginParameters p, short i, PA_Handle h) { *((PA_Handle **)p->fParameters)[i - 1] = h; }

/* Pictures: a MockPicture holding one representation. Only PNG/GIF/JPEG
 * signatures are accepted, as a stand-in for 4D's codec check. */
PA_Picture PA_CreatePicture(void *buf, PA_long32 len) {
    const unsigned char *b = (const unsigned char *)buf;
    bool known = len >= 4 && ((b[0] == 0x89 && b[1] == 'P') || (b[0] == 'G' && b[1] == 'I') || (b[0] == 0xFF && b[1] == 0xD8));
    if (!known) {
        gLastError = (PA_ErrorCode)-1;
        return nullptr;
    }
    gLastError = eER_NoErr;
    return new MockPicture{std::vector<uint8_t>(b, b + len)};
}
void PA_DisposePicture(PA_Picture p) { delete (MockPicture *)p; }
PA_Picture PA_GetPictureParameter(PA_PluginParameters p, short i) { return *((PA_Picture **)p->fParameters)[i - 1]; }
void PA_SetPictureParameter(PA_PluginParameters p, short i, PA_Picture pict) {
    PA_Picture *slot = ((PA_Picture **)p->fParameters)[i - 1];
    if (*slot) PA_DisposePicture(*slot);
    *slot = pict;
}
PA_Unistring PA_GetPictureData(PA_Picture pict, PA_long32 index, PA_Handle h) {
    PA_Unistring u{0, nullptr, 0, 0};
    MockPicture *mp = (MockPicture *)pict;
    if (!mp || index != 1) {
        gLastError = (PA_ErrorCode)-1;
        return u;
    }
    gLastError = eER_NoErr;
    if (h) {
        PA_SetHandleSize(h, (PA_long32)mp->bytes.size());
        memcpy(*h, mp->bytes.data(), mp->bytes.size());
    }
    return u;
}
}
