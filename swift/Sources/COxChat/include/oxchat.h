#ifndef OXCHAT_H
#define OXCHAT_H

// C ABI of the 0xchat engine (crates/ffi). One JSON-in/JSON-out call carries
// every operation; see crates/ffi/src/calls.rs for the method list.

typedef struct OxEngine OxEngine;

OxEngine *oxc_new(void (*wake)(void *), void *ctx);
void oxc_free(OxEngine *engine);
char *oxc_call(OxEngine *engine, const char *method, const char *args);
void oxc_string_free(char *s);

#endif
