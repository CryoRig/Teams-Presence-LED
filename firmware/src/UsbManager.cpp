#include "UsbManager.h"
#include "HardwareConfig.h"
#if TPB_LED_POWER_PIN >= 0
#include "tusb.h"
#endif

UsbManager* UsbManager::instance = nullptr;

void CustomUSBHIDVendor::_onOutput(uint8_t report_id, const uint8_t* buffer, uint16_t len) {
    // If len == 6, TinyUSB did not strip the Report ID. If len == 5, it did.
    uint8_t offset = (len >= 6 && buffer[0] == HID_REPORT_ID_VENDOR) ? 1 : 0;
    
    // We need at least 4 bytes of payload (cmd, p1, p2, p3)
    if (len >= offset + 4) {
        HidCommand cmd;
        cmd.cmd = buffer[offset];
        cmd.p1 = buffer[offset + 1];
        cmd.p2 = buffer[offset + 2];
        cmd.p3 = buffer[offset + 3];
        cmd.p4 = len >= offset + 5 ? buffer[offset + 4] : 0;
        
        if (UsbManager::instance && UsbManager::instance->cmdQueue) {
            // Runs in the TinyUSB task (not an ISR). Bypasses TinyUSB's rx_queue and the
            // ephemeral-pointer pitfalls of the esp_event system.
            if (xQueueSend(UsbManager::instance->cmdQueue, &cmd, 0) != pdTRUE
                && UsbManager::instance->droppedCommands < 0xFF) {
                UsbManager::instance->droppedCommands++;
            }
        }
    }
}

UsbManager::UsbManager() : vendor(5) {
    instance = this;
    // 20 commands should be more than enough to handle rapid burst of commands
    cmdQueue = xQueueCreate(20, sizeof(HidCommand));
}

UsbManager::~UsbManager() {
    instance = nullptr;
    if (cmdQueue) {
        vQueueDelete(cmdQueue);
    }
}

void UsbManager::begin(UsbCommandCallback callback) {
    cmdCallback = callback;
    vendor.begin();
    USB.productName(USB_PRODUCT);
    USB.manufacturerName(USB_MANUFACTURER);
    USB.VID(TPB_USB_VID);
    USB.PID(TPB_USB_PID);
#if TPB_LED_POWER_PIN >= 0
    USB.usbPower(500);
    USB.usbAttributes(0x80);
#endif
    USB.begin();
}

bool UsbManager::ledPowerAllowed() const {
#if TPB_LED_POWER_PIN >= 0
    return tud_mounted() && !tud_suspended();
#else
    return true;
#endif
}

void UsbManager::sendVersion(uint8_t major, uint8_t minor, uint8_t patch, uint8_t variant) {
    uint8_t ver_response[5] = {0x0A, major, minor, patch, variant};
    vendor.write(ver_response, sizeof(ver_response));
}

void UsbManager::sendResponse(uint8_t status, uint8_t value) {
    uint8_t response[5] = {status, value, 0, 0, 0};
    vendor.write(response, sizeof(response));
}

void UsbManager::sendCalibration(uint8_t red, uint8_t green, uint8_t blue, uint8_t gamma) {
    uint8_t response[5] = {0x0B, red, green, blue, gamma};
    vendor.write(response, sizeof(response));
}

void UsbManager::sendLedCount(uint8_t active, uint8_t saved, uint8_t maximum) {
    uint8_t response[5] = {0x0F, active, saved, maximum, 0};
    vendor.write(response, sizeof(response));
}

void UsbManager::sendLedType(uint8_t active, uint8_t saved, uint8_t count, uint8_t flags) {
    uint8_t response[5] = {0x11, active, saved, count, flags};
    vendor.write(response, sizeof(response));
}

void UsbManager::loop() {
    HidCommand cmd;
    // Read from our safe queue and dispatch
    while (cmdQueue && xQueueReceive(cmdQueue, &cmd, 0) == pdTRUE) {
        if (cmdCallback) {
            cmdCallback(cmd.cmd, cmd.p1, cmd.p2, cmd.p3, cmd.p4);
        }
    }
}

uint8_t UsbManager::takeDroppedCommandCount() {
    uint8_t count = droppedCommands;
    droppedCommands = 0;
    return count;
}
