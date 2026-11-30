#pragma once
#include <stdint.h>

template <typename Color>
bool updateFrame(Color* current, const Color* next, uint8_t count) {
    bool changed = false;
    for (uint8_t i = 0; i < count; ++i) {
        if (current[i] != next[i]) {
            current[i] = next[i];
            changed = true;
        }
    }
    return changed;
}

template <typename Color>
void blendFrame(Color* next, const Color* previous, uint8_t count, uint8_t progress) {
    for (uint8_t i = 0; i < count; ++i) {
        next[i] = blend(previous[i], next[i], progress);
    }
}
