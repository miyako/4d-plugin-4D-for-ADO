#pragma once
#include "4DPluginAPI.h"
#include <string>
#include <vector>
#include <cstdint>

struct MockResult {
    PA_long32 longint = 0;
    std::u16string text;
};

struct MockPicture {
    std::vector<uint8_t> bytes;
};

extern PA_long32 gMockProcess;
std::u16string to_u16(const PA_Unistring &u);
void set_u16(PA_Unistring &u, const std::u16string &s);
