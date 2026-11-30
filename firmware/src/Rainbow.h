#pragma once
#include <stdint.h>

namespace rainbow {

static const uint8_t MIN_SPEED = 1;
static const uint8_t MAX_SPEED = 100;
static const uint32_t CYCLE = 3300000;

inline bool validSpeed(uint8_t speed) {
    return speed >= MIN_SPEED && speed <= MAX_SPEED;
}

// Speed 1 completes a cycle in 30 seconds; speed 100 takes 3 seconds.
inline uint32_t advance(uint32_t phase, uint32_t elapsedMs, uint8_t speed) {
    uint32_t rate = 110 + (speed - 1) * 10;
    return (uint32_t)((phase + (uint64_t)elapsedMs * rate) % CYCLE);
}

inline uint8_t hue(uint32_t phase) {
    return (uint8_t)((phase * 256) / CYCLE);
}

} // namespace rainbow
