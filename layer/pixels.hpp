#pragma once
#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <stdexcept>
#include <vulkan/vulkan.h>

namespace wffp {
using RGB = std::array<float, 3>;
inline float linear(float v) {
    return v <= .04045f ? v / 12.92f : std::pow((v + .055f) / 1.055f, 2.4f);
}
inline float srgb(float v) {
    v = std::max(v, 0.f);
    return v <= .0031308f ? v * 12.92f : 1.055f * std::pow(v, 1.f / 2.4f) - .055f;
}
inline float pq_decode(float v) {
    float p = std::pow(std::max(v, 0.f), 1.f / 78.84375f);
    return 10000.f *
           std::pow(std::max(p - .8359375f, 0.f) / std::max(18.8515625f - 18.6875f * p, 1e-6f),
                    1.f / .1593017578125f);
}
inline float pq_encode(float nits) {
    float p = std::pow(std::max(nits, 0.f) / 10000.f, .1593017578125f);
    return std::pow((.8359375f + 18.8515625f * p) / (1.f + 18.6875f * p), 78.84375f);
}
inline float half_decode(uint16_t h) {
    float value = (h & 0x3ff) / 1024.f;
    int e = (h >> 10) & 31;
    value = e == 0 ? std::ldexp(value, -14) : e == 31 ? 0.f : std::ldexp(1.f + value, e - 15);
    return h & 0x8000 ? -value : value;
}
inline uint16_t half_encode(float f) {
    uint32_t u;
    std::memcpy(&u, &f, 4);
    int e = int((u >> 23) & 255) - 127 + 15;
    uint16_t sign = (u >> 16) & 0x8000;
    if (e <= 0) {
        if (e < -10)
            return sign;
        return sign | uint16_t(((u & 0x7fffff) | 0x800000) >> (14 - e));
    }
    if (e >= 31)
        return sign | 0x7bff;
    uint32_t rounded = (u & 0x7fffff) + 0x1000;
    if (rounded & 0x800000) {
        rounded = 0;
        if (++e >= 31)
            return sign | 0x7bff;
    }
    return sign | uint16_t(e << 10) | uint16_t(rounded >> 13);
}
inline unsigned pixel_size(VkFormat f) {
    switch (f) {
    case VK_FORMAT_R8G8B8A8_UNORM:
    case VK_FORMAT_R8G8B8A8_SRGB:
    case VK_FORMAT_B8G8R8A8_UNORM:
    case VK_FORMAT_B8G8R8A8_SRGB:
    case VK_FORMAT_A2B10G10R10_UNORM_PACK32:
    case VK_FORMAT_A2R10G10B10_UNORM_PACK32:
        return 4;
    case VK_FORMAT_R16G16B16A16_SFLOAT:
        return 8;
    default:
        return 0;
    }
}
inline bool supported_space(VkColorSpaceKHR s) {
    return s == VK_COLOR_SPACE_SRGB_NONLINEAR_KHR || s == VK_COLOR_SPACE_HDR10_ST2084_EXT ||
           s == VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT;
}
// Wine/Wayland can replace DXGI's color-space label with PASS_THROUGH after
// configuring the surface through Wayland. Resolve only our pixel decoder;
// never change the color space passed to the presentation engine.
inline VkColorSpaceKHR resolve_space(VkFormat format, VkColorSpaceKHR declared,
                                     const char *mode = nullptr, bool wine_wayland = false) {
    if (declared != VK_COLOR_SPACE_PASS_THROUGH_EXT)
        return declared;
    bool automatic = !mode || !*mode || !std::strcmp(mode, "auto");
    bool packed10 = format == VK_FORMAT_A2B10G10R10_UNORM_PACK32 ||
                    format == VK_FORMAT_A2R10G10B10_UNORM_PACK32;
    bool float16 = format == VK_FORMAT_R16G16B16A16_SFLOAT;
    if (automatic && !wine_wayland)
        return declared;
    if ((automatic || !std::strcmp(mode, "hdr10")) && packed10)
        return VK_COLOR_SPACE_HDR10_ST2084_EXT;
    if ((automatic || !std::strcmp(mode, "scrgb")) && float16)
        return VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT;
    if ((automatic && pixel_size(format) == 4 && !packed10) ||
        (!automatic && !std::strcmp(mode, "srgb") && pixel_size(format)))
        return VK_COLOR_SPACE_SRGB_NONLINEAR_KHR;
    return declared;
}
// All compositing happens in linear Rec.709, measured in nits. scRGB 1.0 = 80 nits.
inline RGB decode(const uint8_t *p, VkFormat f, VkColorSpaceKHR s) {
    RGB c{};
    if (f == VK_FORMAT_R16G16B16A16_SFLOAT) {
        uint16_t h[4];
        std::memcpy(h, p, 8);
        for (int i = 0; i < 3; ++i)
            c[i] = half_decode(h[i]);
    } else if (f == VK_FORMAT_A2B10G10R10_UNORM_PACK32 || f == VK_FORMAT_A2R10G10B10_UNORM_PACK32) {
        uint32_t v;
        std::memcpy(&v, p, 4);
        c = {float(v & 1023) / 1023.f, float((v >> 10) & 1023) / 1023.f,
             float((v >> 20) & 1023) / 1023.f};
        if (f == VK_FORMAT_A2R10G10B10_UNORM_PACK32)
            std::swap(c[0], c[2]);
    } else {
        c = {p[0] / 255.f, p[1] / 255.f, p[2] / 255.f};
        if (f == VK_FORMAT_B8G8R8A8_UNORM || f == VK_FORMAT_B8G8R8A8_SRGB)
            std::swap(c[0], c[2]);
    }
    if (s == VK_COLOR_SPACE_HDR10_ST2084_EXT) {
        for (auto &v : c)
            v = pq_decode(v);
        return {1.660491f * c[0] - .587641f * c[1] - .072850f * c[2],
                -.124550f * c[0] + 1.132900f * c[1] - .008349f * c[2],
                -.018151f * c[0] - .100579f * c[1] + 1.118730f * c[2]};
    }
    for (auto &v : c)
        v = s == VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT ? v * 80.f : linear(v) * 203.f;
    return c;
}
inline void encode(uint8_t *p, RGB c, VkFormat f, VkColorSpaceKHR s) {
    if (s == VK_COLOR_SPACE_HDR10_ST2084_EXT) {
        c = {.627404f * c[0] + .329283f * c[1] + .043313f * c[2],
             .069097f * c[0] + .919540f * c[1] + .011362f * c[2],
             .016391f * c[0] + .088013f * c[1] + .895595f * c[2]};
        for (auto &v : c)
            v = pq_encode(v);
    } else
        for (auto &v : c)
            v = s == VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT ? v / 80.f : srgb(v / 203.f);
    if (f == VK_FORMAT_R16G16B16A16_SFLOAT) {
        uint16_t h[4];
        std::memcpy(h, p, 8);
        for (int i = 0; i < 3; ++i)
            h[i] = half_encode(c[i]);
        std::memcpy(p, h, 8);
    } else if (f == VK_FORMAT_A2B10G10R10_UNORM_PACK32 || f == VK_FORMAT_A2R10G10B10_UNORM_PACK32) {
        if (f == VK_FORMAT_A2R10G10B10_UNORM_PACK32)
            std::swap(c[0], c[2]);
        uint32_t old;
        std::memcpy(&old, p, 4);
        uint32_t v = old & 0xc0000000;
        for (int i = 0; i < 3; ++i)
            v |= uint32_t(std::lround(std::clamp(c[i], 0.f, 1.f) * 1023.f)) << (10 * i);
        std::memcpy(p, &v, 4);
    } else {
        if (f == VK_FORMAT_B8G8R8A8_UNORM || f == VK_FORMAT_B8G8R8A8_SRGB)
            std::swap(c[0], c[2]);
        for (int i = 0; i < 3; ++i)
            p[i] = uint8_t(std::lround(std::clamp(c[i], 0.f, 1.f) * 255.f));
    }
}
inline void blend(uint8_t *dst, const uint8_t *hud, size_t count, VkFormat f, VkColorSpaceKHR s,
                  float nits) {
    unsigned stride = pixel_size(f);
    for (size_t i = 0; i < count; ++i, dst += stride, hud += 4) {
        if (!hud[3])
            continue;
        float alpha = hud[3] / 255.f;
        auto c = decode(dst, f, s);
        for (int k = 0; k < 3; ++k)
            c[k] = c[k] * (1 - alpha) + linear(hud[k] / 255.f) * nits * alpha;
        encode(dst, c, f, s);
    }
}
inline void to_sdr(const uint8_t *src, uint8_t *dst, size_t count, VkFormat f, VkColorSpaceKHR s,
                   float white) {
    unsigned stride = pixel_size(f);
    // SDR is already display-encoded. Avoid a lossy decode/re-encode and make
    // full-frame OCR capture a copy/swizzle rather than millions of pow calls.
    if (s == VK_COLOR_SPACE_SRGB_NONLINEAR_KHR && stride == 4 &&
        f != VK_FORMAT_A2B10G10R10_UNORM_PACK32 && f != VK_FORMAT_A2R10G10B10_UNORM_PACK32) {
        bool bgra = f == VK_FORMAT_B8G8R8A8_UNORM || f == VK_FORMAT_B8G8R8A8_SRGB;
        for (size_t i = 0; i < count; ++i, src += 4, dst += 4) {
            dst[0] = src[bgra ? 2 : 0];
            dst[1] = src[1];
            dst[2] = src[bgra ? 0 : 2];
            dst[3] = 255;
        }
        return;
    }
    static const auto pq = [] {
        std::array<float, 1024> table{};
        for (size_t i = 0; i < table.size(); ++i)
            table[i] = pq_decode(i / 1023.f);
        return table;
    }();
    static const auto display = [] {
        std::array<uint8_t, 65536> table{};
        for (size_t i = 0; i < table.size(); ++i)
            table[i] = uint8_t(std::lround(std::clamp(srgb(i / 65535.f), 0.f, 1.f) * 255));
        return table;
    }();
    for (size_t i = 0; i < count; ++i, src += stride, dst += 4) {
        RGB c;
        if (s == VK_COLOR_SPACE_HDR10_ST2084_EXT && stride == 4 &&
            (f == VK_FORMAT_A2B10G10R10_UNORM_PACK32 || f == VK_FORMAT_A2R10G10B10_UNORM_PACK32)) {
            uint32_t v;
            std::memcpy(&v, src, 4);
            c = {pq[v & 1023], pq[(v >> 10) & 1023], pq[(v >> 20) & 1023]};
            if (f == VK_FORMAT_A2R10G10B10_UNORM_PACK32)
                std::swap(c[0], c[2]);
            c = {1.660491f * c[0] - .587641f * c[1] - .072850f * c[2],
                 -.124550f * c[0] + 1.132900f * c[1] - .008349f * c[2],
                 -.018151f * c[0] - .100579f * c[1] + 1.118730f * c[2]};
        } else
            c = decode(src, f, s);
        // White-normalized clipping keeps SDR UI theme colors stable for OCR.
        for (int k = 0; k < 3; ++k)
            dst[k] = display[size_t(std::lround(std::clamp(c[k] / white, 0.f, 1.f) * 65535))];
        dst[3] = 255;
    }
}
} // namespace wffp
