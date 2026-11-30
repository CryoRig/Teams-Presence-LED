#define FASTLED_RMT5_RECYCLE 1  // Fix RMT channel conflict with USB CDC on ESP32-S3

#include <Arduino.h>
#include <FastLED.h>
#include <math.h>
#include <Preferences.h>
#include <soc/rtc_cntl_reg.h>
#include <soc/rtc_cntl_struct.h>
#include <soc/usb_serial_jtag_struct.h>
#include "UsbManager.h"
#include "protocol.h"
#include "HardwareConfig.h"
#include "Rainbow.h"
#include "LedFrames.h"

using namespace proto;

UsbManager usbManager;

#if TPB_LED_POWER_PIN >= 0
template <int DATA_PIN, EOrder RGB_ORDER = GRB>
class LampWS2812BV5Controller
    : public fl::ClocklessControllerImpl<DATA_PIN, fl::TIMING_WS2812B_V5,
                                         RGB_ORDER, 0, false, 300> {};
#define TPB_LED_CHIPSET LampWS2812BV5Controller
#else
#define TPB_LED_CHIPSET WS2812B
#endif


// --- Firmware Version ---
#define FW_VERSION_MAJOR 0
#define FW_VERSION_MINOR 8
#define FW_VERSION_PATCH 0
// Hardware variant byte in the VERSION response (protocol.md). 1 = Seeed XIAO ESP32-S3. 2 = TPL01B
#define HW_VARIANT TPB_HW_VARIANT

// --- Configuration ---
#define LED_PIN          2        // GPIO2 (D1 on XIAO ESP32-S3) — avoids strapping pin GPIO1
#define MAX_LEDS         TPB_MAX_LED_COUNT
#define DEFAULT_LED_COUNT 8
#define BRIGHTNESS       255      // Max brightness — protocol RGB values control intensity
#define WATCHDOG_TIMEOUT 60000    // 60 seconds without PING → disconnected state
#define FRAME_MS         17       // ~16.67 ms → 60 FPS (rounded to nearest ms)

// Breathing speed constants (radians per frame at 60 FPS)
// Full sine cycle = 2π radians. At 60 FPS:
//   3-second cycle: 2π / (60 × 3) ≈ 0.0349
//   5-second cycle: 2π / (60 × 5) ≈ 0.0209
#define BREATHE_SPEED_MODERATE 0.0349f
#define BREATHE_SPEED_SLOW     0.0209f

CRGB leds[MAX_LEDS];
CRGB bootColors[MAX_LEDS];
CRGB logicalColors[MAX_LEDS];
CRGB frameColors[MAX_LEDS];
CRGB previousColors[MAX_LEDS];
uint8_t ledCount = DEFAULT_LED_COUNT;
uint8_t savedLedCount = DEFAULT_LED_COUNT;
CLEDController* ledController = nullptr;
Preferences hardwarePreferences;

// Signal family a controller is instantiated for. Chipsets whose timing is not WS2812-compatible
// need a new driver here plus a controller selected in setup(); switching drivers requires a restart.
enum LedDriver : uint8_t {
    LED_DRIVER_WS2812_800K,
};

struct LedTypeSpec {
    LedDriver driver;
    uint8_t channels;     // 3 = RGB, 4 = RGBW
    uint16_t whiteKelvin; // nominal CCT of the W die; informational until a colorimetric mode is used
};

// Indexed by proto::LedType. SK6812 timing is interoperable with the WS2812 driver.
static const LedTypeSpec LED_TYPES[LED_TYPE_COUNT] = {
    /* LED_TYPE_WS2812B      */ {LED_DRIVER_WS2812_800K, 3, 0},
    /* LED_TYPE_SK6812_RGBW  */ {LED_DRIVER_WS2812_800K, 4, 6000},
    /* LED_TYPE_SK6812_RGBNW */ {LED_DRIVER_WS2812_800K, 4, 4500},
    /* LED_TYPE_SK6812_RGBWW */ {LED_DRIVER_WS2812_800K, 4, 3000},
};
static const LedDriver BOOTED_DRIVER = LED_DRIVER_WS2812_800K;
uint8_t ledType = LED_TYPE_WS2812B;
uint8_t savedLedType = LED_TYPE_WS2812B;

enum State {
    STATE_OFF,
    STATE_SOLID,
    STATE_BREATHE,
    STATE_BREATHE_SLOW,
    STATE_RAINBOW,
    STATE_RAINBOW_RING,
    STATE_DISCONNECTED,
    STATE_CALIBRATION_TEST
};

struct LedCalibration {
    uint8_t redGain;
    uint8_t greenGain;
    uint8_t blueGain;
    uint8_t gammaTenths;
};

// Schema 1 allowed gains up to 200, which only clipped; schema 2 is attenuation-only (0-100).
static const uint8_t CALIBRATION_SCHEMA = 2;
static const uint8_t MAX_GAIN = 100;
static const LedCalibration NEUTRAL_CALIBRATION = {100, 100, 100, 10};
LedCalibration calibration = NEUTRAL_CALIBRATION;
Preferences calibrationPreferences;

State currentState = STATE_OFF;
CRGB targetColor = CRGB::Black;
State lastCommandedState = STATE_OFF;
CRGB lastCommandedColor = CRGB::Black;
CRGB calibrationTestColor = CRGB::White;
unsigned long lastHeartbeat = 0;
unsigned long lastFrameTime = 0;
unsigned long lastUsbKeepalive = 0;
float breatheAngle = 0.0f;
uint32_t rainbowPhase = 0;
uint8_t rainbowSpeed = 50;

// Transition state
unsigned long transitionStartTime = 0;
bool isTransitioning = false;
unsigned int transitionDurationMs = 500;


// --- Helper: set all LEDs to a color and show ---
LedCalibration calibrationDefaultsForVariant(uint8_t variant) {
    switch (variant) {
        case 1: return NEUTRAL_CALIBRATION;
        default: return NEUTRAL_CALIBRATION;
    }
}

LedCalibration clampCalibration(LedCalibration value) {
    value.redGain = min(value.redGain, MAX_GAIN);
    value.greenGain = min(value.greenGain, MAX_GAIN);
    value.blueGain = min(value.blueGain, MAX_GAIN);
    value.gammaTenths = constrain(value.gammaTenths, (uint8_t)5, (uint8_t)30);
    return value;
}

// Scale a legacy profile so its strongest channel is 100, keeping the channel ratios.
LedCalibration normalizeCalibration(LedCalibration value) {
    uint8_t peak = max(value.redGain, max(value.greenGain, value.blueGain));
    if (peak > MAX_GAIN) {
        value.redGain = ((uint16_t)value.redGain * MAX_GAIN + peak / 2) / peak;
        value.greenGain = ((uint16_t)value.greenGain * MAX_GAIN + peak / 2) / peak;
        value.blueGain = ((uint16_t)value.blueGain * MAX_GAIN + peak / 2) / peak;
    }
    return clampCalibration(value);
}

void saveCalibration();

void loadCalibration() {
    calibration = calibrationDefaultsForVariant(HW_VARIANT);
    calibrationPreferences.begin("led-cal", true);
    uint8_t schema = calibrationPreferences.getUChar("schema", 0);
    if (schema == 1 || schema == CALIBRATION_SCHEMA) {
        calibration.redGain = calibrationPreferences.getUChar("red", calibration.redGain);
        calibration.greenGain = calibrationPreferences.getUChar("green", calibration.greenGain);
        calibration.blueGain = calibrationPreferences.getUChar("blue", calibration.blueGain);
        calibration.gammaTenths = calibrationPreferences.getUChar("gamma", calibration.gammaTenths);
    }
    calibrationPreferences.end();

    if (schema == 1) {
        calibration = normalizeCalibration(calibration);
        saveCalibration(); // one-time migration to schema 2
    } else {
        calibration = clampCalibration(calibration);
    }
}

void saveCalibration() {
    calibration = clampCalibration(calibration);
    calibrationPreferences.begin("led-cal", false);
    calibrationPreferences.putUChar("schema", CALIBRATION_SCHEMA);
    calibrationPreferences.putUChar("red", calibration.redGain);
    calibrationPreferences.putUChar("green", calibration.greenGain);
    calibrationPreferences.putUChar("blue", calibration.blueGain);
    calibrationPreferences.putUChar("gamma", calibration.gammaTenths);
    calibrationPreferences.end();
}

CRGB calibratedColor(CRGB color) {
    color.r = min(255, ((int)color.r * calibration.redGain + 50) / 100);
    color.g = min(255, ((int)color.g * calibration.greenGain + 50) / 100);
    color.b = min(255, ((int)color.b * calibration.blueGain + 50) / 100);
    if (calibration.gammaTenths != 10) {
        color = applyGamma_video(color, calibration.gammaTenths / 10.0f);
    }
    return color;
}

uint8_t clampLedCount(uint8_t count) {
    return constrain(count, (uint8_t)1, (uint8_t)MAX_LEDS);
}

void loadLedCount() {
    hardwarePreferences.begin("led-hw", true);
    savedLedCount = clampLedCount(hardwarePreferences.getUChar("count", DEFAULT_LED_COUNT));
    hardwarePreferences.end();
    ledCount = savedLedCount;
}

void saveLedCount() {
    savedLedCount = ledCount;
    hardwarePreferences.begin("led-hw", false);
    hardwarePreferences.putUChar("count", savedLedCount);
    hardwarePreferences.end();
}

// Resize the active chain; pixels beyond the new count are blanked first so they do not keep stale color.
void applyLedCount(uint8_t count) {
    count = clampLedCount(count);
    if (count == ledCount) return;
    if (count < ledCount) {
        fill_solid(leds + count, ledCount - count, CRGB::Black);
        FastLED.show();
    }
    uint8_t firstChanged = min(count, ledCount);
    uint8_t changedCount = max(count, ledCount) - firstChanged;
    fill_solid(logicalColors + firstChanged, changedCount, CRGB::Black);
    fill_solid(previousColors + firstChanged, changedCount, CRGB::Black);
    ledCount = count;
    if (ledController) ledController->setLeds(leds, ledCount);
}

uint8_t supportedLedTypeCount() {
    return TPB_LED_POWER_PIN < 0 ? LED_TYPE_COUNT : 1;
}

bool isValidLedType(uint8_t type) {
    return type < supportedLedTypeCount();
}

void loadLedType() {
    hardwarePreferences.begin("led-hw", true);
    uint8_t stored = hardwarePreferences.getUChar("type", LED_TYPE_WS2812B);
    hardwarePreferences.end();
    savedLedType = isValidLedType(stored) ? stored : LED_TYPE_WS2812B;
    ledType = savedLedType;
}

void saveLedType() {
    savedLedType = ledType;
    hardwarePreferences.begin("led-hw", false);
    hardwarePreferences.putUChar("type", savedLedType);
    hardwarePreferences.end();
}

// The RMT5 driver re-reads the controller's RGBW setting every frame, so RGB<->RGBW switches live.
void applyLedType(uint8_t type) {
    if (!isValidLedType(type)) return;
    ledType = type;
    if (!ledController) return;
    const LedTypeSpec& spec = LED_TYPES[type];
    if (spec.channels == 4) {
        ledController->setRgbw(fl::Rgbw(spec.whiteKelvin, fl::RGBW_MODE::kRGBWExactColors));
    } else {
        ledController->clearWhiteChannel();
    }
}

uint8_t ledTypeFlags() {
    return LED_TYPES[ledType].driver != BOOTED_DRIVER ? LED_TYPE_FLAG_RESTART_REQUIRED : 0;
}

void showBootColors() {
    for (int i = 0; i < ledCount; i++) {
        leds[i] = calibratedColor(bootColors[i]);
    }
    FastLED.show();
}

void refreshFrame() {
    for (int i = 0; i < ledCount; i++) {
        leds[i] = calibratedColor(logicalColors[i]);
    }
    FastLED.show();
}

void showFrame(const CRGB* colors, bool force = false) {
    bool changed = updateFrame(logicalColors, colors, ledCount);
    if (changed || force) refreshFrame();
}

void showSolid(CRGB color, bool force = false) {
    fill_solid(frameColors, ledCount, color);
    showFrame(frameColors, force);
}

// --- Helper: start a transition if enabled ---
void startStateTransition() {
    if (transitionDurationMs > 0) {
        for (int i = 0; i < ledCount; i++) previousColors[i] = logicalColors[i];
        transitionStartTime = millis();
        isTransitioning = true;
    }
}

// --- Helper: advance breathe animation by one frame and return color ---
// Wraps breatheAngle to [0, 2π) to prevent float precision loss over time.
CRGB getBreatheColor(float speed, CRGB color) {
    breatheAngle += speed;
    if (breatheAngle >= TWO_PI) breatheAngle -= TWO_PI;
    float scale = (sinf(breatheAngle) + 1.0f) / 2.0f;
    scale = scale * scale; // Approximate gamma 2.0 — simple and effective
    return CRGB(
        (uint8_t)(color.r * scale),
        (uint8_t)(color.g * scale),
        (uint8_t)(color.b * scale)
    );
}

// --- Boot animation: rainbow wave across LEDs ---
void bootAnimation() {
    const int frames = 90;  // ~1.5 seconds at 60 FPS
    for (int f = 0; f < frames; f++) {
        for (int i = 0; i < ledCount; i++) {
            // Each LED gets a hue offset based on its position + the current frame
            uint8_t hue = (i * 256 / ledCount) + (f * 4);
            bootColors[i] = CHSV(hue, 255, 255);
        }
        showBootColors();
        delay(FRAME_MS);
    }
    // Fade out
    for (int b = 255; b >= 0; b -= 8) {
        FastLED.setBrightness(b);
        showBootColors();
        delay(10);
    }
    FastLED.setBrightness(0);
    showBootColors();
    // Restore full brightness and clear
    FastLED.setBrightness(BRIGHTNESS);
    showSolid(CRGB::Black, true);
}

// --- HID Callback ---
// Any valid command proves the host is alive: refresh the watchdog and leave the disconnected state.
static void markHostAlive() {
    if (currentState == STATE_DISCONNECTED) {
        startStateTransition();
        currentState = lastCommandedState;
        targetColor = lastCommandedColor;
    }
    lastHeartbeat = millis();
}

static void setPresenceState(State state, CRGB color) {
    // A running calibration test keeps the LEDs; only the state to restore afterwards is updated.
    if (currentState != STATE_CALIBRATION_TEST) {
        startStateTransition();
        currentState = state;
    }
    targetColor = color;
    lastCommandedState = state;
    lastCommandedColor = color;
    lastHeartbeat = millis();
}

static void exitCalibrationTest() {
    if (currentState == STATE_CALIBRATION_TEST) {
        startStateTransition();
        currentState = lastCommandedState;
        targetColor = lastCommandedColor;
    }
}

void onUsbCommand(uint8_t cmd, uint8_t p1, uint8_t p2, uint8_t p3, uint8_t p4) {
    uint8_t response[2] = {STATUS_OK, 0x00};

    switch (cmd) {
        case CMD_PING:
            response[0] = STATUS_PONG;
            markHostAlive();
            break;
        case CMD_OFF:
            setPresenceState(STATE_OFF, CRGB::Black);
            break;
        case CMD_SOLID:
            setPresenceState(STATE_SOLID, CRGB(p1, p2, p3));
            break;
        case CMD_BREATHE:
            setPresenceState(STATE_BREATHE, CRGB(p1, p2, p3));
            break;
        case CMD_BREATHE_SLOW:
            setPresenceState(STATE_BREATHE_SLOW, CRGB(p1, p2, p3));
            break;
        case CMD_RAINBOW:
        case CMD_RAINBOW_RING:
            if (!rainbow::validSpeed(p1)) {
                markHostAlive();
                response[0] = STATUS_ERROR;
                break;
            }
            rainbowSpeed = p1;
            setPresenceState(cmd == CMD_RAINBOW ? STATE_RAINBOW : STATE_RAINBOW_RING, CRGB::Black);
            break;
        case CMD_BRIGHTNESS:
            FastLED.setBrightness(p1);
            refreshFrame();
            markHostAlive();
            break;
        case CMD_TRANSITION:
            transitionDurationMs = ((uint16_t)p1 << 8) | p2;
            if (transitionDurationMs > MAX_TRANSITION_MS) transitionDurationMs = MAX_TRANSITION_MS;
            markHostAlive();
            break;
        case CMD_RESET:
            ESP.restart();
            break;
        case CMD_BOOTLOADER:
            usbManager.sendResponse(STATUS_OK, 0);
            delay(250);
            USB_SERIAL_JTAG.conf0.phy_sel = 0;
            USB_SERIAL_JTAG.conf0.pad_pull_override = 0;
            USB_SERIAL_JTAG.conf0.dp_pullup = 1;
            USB_SERIAL_JTAG.conf0.usb_pad_enable = 1;
            RTCCNTL.usb_conf.sw_hw_usb_phy_sel = 1;
            RTCCNTL.usb_conf.sw_usb_phy_sel = 0;
            REG_WRITE(RTC_CNTL_OPTION1_REG, RTC_CNTL_FORCE_DOWNLOAD_BOOT);
            REG_WRITE(RTC_CNTL_OPTIONS0_REG, RTC_CNTL_SW_SYS_RST);
            for (;;) delay(1000);
        case CMD_VERSION:
            markHostAlive();
            usbManager.sendVersion(FW_VERSION_MAJOR, FW_VERSION_MINOR, FW_VERSION_PATCH, HW_VARIANT);
            return; // Skip default 2-byte response
        case CMD_GET_CALIBRATION:
            markHostAlive();
            usbManager.sendCalibration(calibration.redGain, calibration.greenGain,
                                       calibration.blueGain, calibration.gammaTenths);
            return;
        case CMD_PREVIEW_CALIBRATION:
            calibration = clampCalibration({p1, p2, p3, p4});
            refreshFrame();
            markHostAlive();
            break;
        case CMD_SAVE_CALIBRATION:
            saveCalibration();
            exitCalibrationTest();
            markHostAlive();
            break;
        case CMD_CALIBRATION_TEST:
            markHostAlive();
            if (p1 == CAL_TEST_EXIT) {
                // Discard the previewed profile and show the stored one again.
                loadCalibration();
                exitCalibrationTest();
                refreshFrame();
                break;
            }
            isTransitioning = false;
            currentState = STATE_CALIBRATION_TEST;
            calibrationTestColor = p1 == CAL_TEST_MID_GRAY ? CRGB(128, 128, 128) : CRGB::White;
            showSolid(calibrationTestColor, true);
            break;
        case CMD_GET_LED_COUNT:
            markHostAlive();
            usbManager.sendLedCount(ledCount, savedLedCount, MAX_LEDS);
            return;
        case CMD_SET_LED_COUNT:
            markHostAlive();
            if (p1 == 0) {
                response[0] = STATUS_ERROR;
                break;
            }
            applyLedCount(p1);
            if (p2 == LED_COUNT_PERSIST) saveLedCount();
            refreshFrame();
            break;
        case CMD_GET_LED_TYPE:
            markHostAlive();
            usbManager.sendLedType(ledType, savedLedType, supportedLedTypeCount(), ledTypeFlags());
            return;
        case CMD_SET_LED_TYPE:
            markHostAlive();
            if (!isValidLedType(p1)) {
                response[0] = STATUS_ERROR;
                break;
            }
            applyLedType(p1);
            if (p2 == LED_TYPE_PERSIST) saveLedType();
            refreshFrame();
            break;
        default:
            response[0] = STATUS_ERROR;
            break;
    }

    usbManager.sendResponse(response[0], response[1]);
}

void setup() {
#if TPB_LED_POWER_PIN >= 0
    digitalWrite(TPB_LED_POWER_PIN, LOW);
    pinMode(TPB_LED_POWER_PIN, OUTPUT);
#endif
    usbManager.begin(onUsbCommand);

    loadLedCount();
    ledController = &FastLED.addLeds<TPB_LED_CHIPSET, LED_PIN, GRB>(leds, MAX_LEDS);
    ledController->setLeds(leds, ledCount);
    loadLedType();
    applyLedType(savedLedType);
    FastLED.setMaxPowerInVoltsAndMilliamps(5, TPB_LED_BUDGET_MA);
    FastLED.setBrightness(BRIGHTNESS);
    loadCalibration();
#if TPB_LED_POWER_PIN < 0
    showSolid(CRGB::Black);
#endif

#if TPB_LED_POWER_PIN < 0
    bootAnimation();
#endif

    lastHeartbeat = millis();
}

void loop() {
#if TPB_LED_POWER_PIN >= 0
    static bool ledPowerEnabled = false;
    bool enableLedPower = usbManager.ledPowerAllowed();
    if (enableLedPower != ledPowerEnabled) {
        digitalWrite(LED_PIN, LOW);
        digitalWrite(TPB_LED_POWER_PIN, enableLedPower ? HIGH : LOW);
        ledPowerEnabled = enableLedPower;
        if (enableLedPower) {
            delay(10);
            fill_solid(leds, MAX_LEDS, CRGB::Black);
            FastLED.show();
            fill_solid(logicalColors, MAX_LEDS, CRGB::Black);
        }
    }
    if (!enableLedPower) {
        return;
    }
#endif
    usbManager.loop();

    unsigned long now = millis();
    if (now - lastUsbKeepalive >= 1000) {
        lastUsbKeepalive = now;
        // Keepalive carries the dropped-command count so a flooding host is visible.
        usbManager.sendResponse(STATUS_KEEPALIVE, usbManager.takeDroppedCommandCount());
    }

    // 2. Watchdog Check — any command resets the timer
    if (currentState != STATE_DISCONNECTED && now - lastHeartbeat > WATCHDOG_TIMEOUT) {
        startStateTransition();
        currentState = STATE_DISCONNECTED;
        breatheAngle = 0;
    }

    // 3. Animation Logic (frame-rate limited)
    if (now - lastFrameTime >= FRAME_MS) {
        unsigned long frameElapsed = now - lastFrameTime;
        lastFrameTime = now;

        CRGB nextColor = CRGB::Black;

        if (currentState == STATE_CALIBRATION_TEST) {
            nextColor = calibrationTestColor;
        } else if (currentState == STATE_BREATHE) {
            nextColor = getBreatheColor(BREATHE_SPEED_MODERATE, targetColor);
        } else if (currentState == STATE_BREATHE_SLOW) {
            nextColor = getBreatheColor(BREATHE_SPEED_SLOW, targetColor);
        } else if (currentState == STATE_RAINBOW || currentState == STATE_RAINBOW_RING) {
            rainbowPhase = rainbow::advance(rainbowPhase, frameElapsed, rainbowSpeed);
            if (currentState == STATE_RAINBOW_RING) {
                fl::fill_rainbow_circular(frameColors, ledCount, rainbow::hue(rainbowPhase), false);
            } else {
                nextColor = CHSV(rainbow::hue(rainbowPhase), 255, 255);
            }
        } else if (currentState == STATE_DISCONNECTED) {
            nextColor = getBreatheColor(BREATHE_SPEED_MODERATE, CRGB(255, 255, 255));
        } else if (currentState == STATE_SOLID) {
            nextColor = targetColor;
        } else if (currentState == STATE_OFF) {
            nextColor = CRGB::Black;
        }

        if (currentState != STATE_RAINBOW_RING) {
            fill_solid(frameColors, ledCount, nextColor);
        }

        if (isTransitioning) {
            unsigned long elapsed = now - transitionStartTime;
            if (elapsed >= transitionDurationMs) {
                isTransitioning = false;
                showFrame(frameColors, true); // Force update at end of transition
            } else {
                uint8_t progress = (elapsed * 255) / transitionDurationMs;
                blendFrame(frameColors, previousColors, ledCount, progress);
                showFrame(frameColors, true);
            }
        } else {
            showFrame(frameColors);
        }
    }
}
