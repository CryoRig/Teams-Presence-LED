#include "../src/Rainbow.h"
#include "../src/LedFrames.h"
#include <cassert>

namespace test {
struct Color {
    int value;
    bool operator!=(const Color& other) const { return value != other.value; }
};

Color blend(Color previous, Color next, uint8_t progress) {
    return {previous.value + (next.value - previous.value) * progress / 255};
}
}

int main() {
    assert(!rainbow::validSpeed(0));
    assert(rainbow::validSpeed(1));
    assert(rainbow::validSpeed(100));
    assert(!rainbow::validSpeed(101));
    assert(!rainbow::validSpeed(255));

    assert(rainbow::hue(rainbow::advance(0, 15000, 1)) == 128);
    assert(rainbow::advance(0, 30000, 1) == 0);
    assert(rainbow::hue(rainbow::advance(0, 1500, 100)) == 128);
    assert(rainbow::advance(0, 3000, 100) == 0);

    uint32_t phase = 0;
    for (int i = 0; i < 1000; ++i) {
        phase = rainbow::advance(phase, 17, 50);
    }
    assert(phase == rainbow::advance(0, 17000, 50));
    assert(rainbow::advance(rainbow::advance(0, 1000, 1), 1000, 100)
        == rainbow::advance(110000, 1000, 100));
    assert(rainbow::advance(0, UINT32_MAX, 100)
        == rainbow::advance(0, UINT32_MAX % 3000, 100));

    test::Color current[] = {{10}, {50}, {90}, {123}};
    test::Color next[] = {{110}, {110}, {110}, {0}};
    const test::Color previous[] = {{10}, {50}, {90}, {123}};
    blendFrame(next, previous, 3, 128);
    assert(next[0].value == 60 && next[1].value == 80 && next[2].value == 100);
    assert(next[3].value == 0);
    assert(updateFrame(current, next, 3));
    assert(current[0].value == 60 && current[1].value == 80 && current[2].value == 100);
    assert(current[3].value == 123);
    assert(!updateFrame(current, next, 3));
}
