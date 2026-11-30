#pragma once

#ifndef TPB_HW_VARIANT
#define TPB_HW_VARIANT 1
#endif

#if TPB_HW_VARIANT == 1
#define TPB_LED_POWER_PIN -1
#define TPB_LED_BUDGET_MA 480
#define TPB_MAX_LED_COUNT 64
#elif TPB_HW_VARIANT == 2
#define TPB_LED_POWER_PIN 4
#define TPB_LED_BUDGET_MA 250
#define TPB_MAX_LED_COUNT 8
#else
#error Unsupported lamp hardware variant
#endif