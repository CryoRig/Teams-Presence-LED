#pragma once
#include <stdint.h>
#include <functional>
#include "USB.h"
#include "USBHIDVendor.h"

// Callback function type: receives cmd and four command parameters.
typedef std::function<void(uint8_t, uint8_t, uint8_t, uint8_t, uint8_t)> UsbCommandCallback;

// Struct to hold exactly the parsed command parameters
struct HidCommand {
    uint8_t cmd;
    uint8_t p1;
    uint8_t p2;
    uint8_t p3;
    uint8_t p4;
};

// Subclass USBHIDVendor to intercept packets before TinyUSB queues them
class CustomUSBHIDVendor : public USBHIDVendor {
public:
    CustomUSBHIDVendor(uint8_t report_size) : USBHIDVendor(report_size) {}
    
    // Override the raw output handler
    void _onOutput(uint8_t report_id, const uint8_t* buffer, uint16_t len) override;
};

// USB HID vendor interface for the XIAO ESP32-S3 (TinyUSB via the Arduino core).
class UsbManager {
public:
    UsbManager();
    ~UsbManager();

    // Initialize USB stack and register callback
    void begin(UsbCommandCallback callback);

    // Send a version response directly to the host
    void sendVersion(uint8_t major, uint8_t minor, uint8_t patch, uint8_t variant);

    // Send a standard status response (5-byte report: status, value, padding)
    void sendResponse(uint8_t status, uint8_t value);

    // Send a calibration profile response (5-byte payload).
    void sendCalibration(uint8_t red, uint8_t green, uint8_t blue, uint8_t gamma);

    // Send the active, saved, and maximum LED count (5-byte payload).
    void sendLedCount(uint8_t active, uint8_t saved, uint8_t maximum);

    // Send the active and saved LED type, the number of known types, and flags (5-byte payload).
    void sendLedType(uint8_t active, uint8_t saved, uint8_t count, uint8_t flags);

    // Dispatch queued commands to the callback; call from loop()
    void loop();

    bool ledPowerAllowed() const;

    // Commands dropped because the queue was full since the last call; resets the counter.
    uint8_t takeDroppedCommandCount();

private:
    CustomUSBHIDVendor vendor;
    UsbCommandCallback cmdCallback;
    QueueHandle_t cmdQueue;
    volatile uint8_t droppedCommands = 0;
    static UsbManager* instance;
    friend class CustomUSBHIDVendor;
};
