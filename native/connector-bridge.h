#ifndef MOTIVE_CONNECTOR_BRIDGE_H
#define MOTIVE_CONNECTOR_BRIDGE_H
#include <stddef.h>
#include <stdint.h>

/* H23 platform connectors. Two small native services for the Rust connector
 * workers; neither touches libobs, GPUI or the main thread.
 *
 * HTTP: one synchronous request over an ephemeral NSURLSession (system trust
 * store, no cookies, no cache, no credential storage, redirects refused).
 * Never call it on the main thread. Returns 0 when an HTTP response arrived,
 * 1 transport failure, 2 timeout, 3 response too large, 4 invalid arguments.
 * The body buffer is owned by the caller and released (wiped) with
 * motive_connector_buffer_free. */
int motive_connector_http(const char *method, const char *url, const char *headers,
                          const uint8_t *body, size_t body_length, double timeout_seconds,
                          int *status, uint8_t **response, size_t *response_length);
void motive_connector_buffer_free(uint8_t *bytes, size_t length);

/* Keychain vault. Result codes follow destination-credential: 0 ok, 1 missing,
 * 2 access denied, 3 Keychain failure, 4 invalid data, 5 binding mismatch,
 * 6 signed identity unavailable.
 *
 * kind 0: connector secret (OAuth tokens, owner's client secret). Stored under
 *   its own service, reference "ct_<uuid>". Readable back by the connector
 *   worker only through motive_connector_secret_load.
 * kind 1: stream key. Stored exactly like the secure sheet does (same service,
 *   v2 destination binding, reference "kc_<uuid>") so the approved RTMPS
 *   service reads it. This bridge can write and delete it but has no reader:
 *   motive_connector_secret_load refuses every "kc_" reference. */
int motive_connector_secret_store(int kind, const char *binding, const uint8_t *secret,
                                  size_t length, char reference[40]);
int motive_connector_secret_replace(const char *reference, const char *binding,
                                    const uint8_t *secret, size_t length);
int motive_connector_secret_load(const char *reference, const char *binding,
                                 uint8_t **secret, size_t *length);
int motive_connector_secret_delete(const char *reference, const char *binding);
#endif
