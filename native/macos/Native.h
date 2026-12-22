#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
bool mdn_captured(void);
// Buffers are borrowed only during calls. The provider must copy before enqueuing.
typedef void (*MDNPost)(const void *context, const uint8_t *bytes, size_t length);
void mdn_run(const void *context, MDNPost post);
void mdn_dispatch(const uint8_t *bytes, size_t length);
