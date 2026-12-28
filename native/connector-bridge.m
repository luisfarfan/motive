/* H23 platform connectors: HTTPS transport and Keychain vault for the Rust
 * connector workers. No libobs or GPUI calls. Nothing here logs a URL, header,
 * body or secret, and no function returns a stream key to its caller. */
#import <Foundation/Foundation.h>
#import <Security/Security.h>
#include <stdlib.h>
#include <string.h>
#include "connector-bridge.h"

static NSString *const connector_token_service = @"local.motive.connectors.v1";
static NSString *const connector_stream_service = @"local.motive.streaming.v1";
static const size_t connector_response_limit = 1024 * 1024;
static const size_t connector_token_limit = 16 * 1024;

static void connector_clear(void *bytes, size_t count) {
    volatile unsigned char *p = bytes; while (count--) *p++ = 0;
}
void motive_connector_buffer_free(uint8_t *bytes, size_t length) {
    if (!bytes) return;
    connector_clear(bytes, length); free(bytes);
}

@interface MotiveConnectorSession : NSObject <NSURLSessionTaskDelegate>
@end
@implementation MotiveConnectorSession
/* OAuth and API calls here never need a redirect. Refusing them keeps a token
 * from following a Location header to another host. */
- (void)URLSession:(NSURLSession *)session task:(NSURLSessionTask *)task
    willPerformHTTPRedirection:(NSHTTPURLResponse *)response newRequest:(NSURLRequest *)request
    completionHandler:(void (^)(NSURLRequest *))completionHandler {
    (void)session; (void)task; (void)response; (void)request;
    completionHandler(nil);
}
@end

int motive_connector_http(const char *method, const char *url, const char *headers,
                          const uint8_t *body, size_t body_length, double timeout_seconds,
                          int *status, uint8_t **response, size_t *response_length) {
    @autoreleasepool {
        if (!method || !url || !status || !response || !response_length || [NSThread isMainThread]
            || strnlen(url, 4097) > 4096 || body_length > connector_response_limit
            || timeout_seconds < 1 || timeout_seconds > 120) return 4;
        *status = 0; *response = NULL; *response_length = 0;
        NSURL *target = [NSURL URLWithString:@(url)];
        if (!target || !target.host.length || !([target.scheme isEqual:@"https"] || [target.scheme isEqual:@"http"])
            || target.user || target.password) return 4;
        NSMutableURLRequest *request = [NSMutableURLRequest requestWithURL:target
            cachePolicy:NSURLRequestReloadIgnoringLocalAndRemoteCacheData timeoutInterval:timeout_seconds];
        request.HTTPMethod = @(method);
        request.HTTPShouldHandleCookies = NO;
        if (headers) {
            for (NSString *line in [@(headers) componentsSeparatedByString:@"\n"]) {
                NSRange separator = [line rangeOfString:@": "];
                if (separator.location == NSNotFound || !separator.location) continue;
                [request setValue:[line substringFromIndex:NSMaxRange(separator)]
                    forHTTPHeaderField:[line substringToIndex:separator.location]];
            }
        }
        if (body && body_length) request.HTTPBody = [NSData dataWithBytes:body length:body_length];
        NSURLSessionConfiguration *configuration = NSURLSessionConfiguration.ephemeralSessionConfiguration;
        configuration.HTTPCookieStorage = nil; configuration.URLCache = nil;
        configuration.URLCredentialStorage = nil; configuration.HTTPShouldSetCookies = NO;
        configuration.requestCachePolicy = NSURLRequestReloadIgnoringLocalAndRemoteCacheData;
        configuration.timeoutIntervalForRequest = timeout_seconds;
        configuration.timeoutIntervalForResource = timeout_seconds;
        configuration.connectionProxyDictionary = [target.host isEqual:@"127.0.0.1"] ? @{} : nil;
        MotiveConnectorSession *delegate = [MotiveConnectorSession new];
        NSURLSession *session = [NSURLSession sessionWithConfiguration:configuration delegate:delegate delegateQueue:nil];
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        __block int result = 1; __block int code = 0; __block NSData *payload = nil;
        NSURLSessionDataTask *task = [session dataTaskWithRequest:request
            completionHandler:^(NSData *data, NSURLResponse *reply, NSError *error) {
                if ([reply isKindOfClass:NSHTTPURLResponse.class] && (!error || data)) {
                    code = (int)((NSHTTPURLResponse *)reply).statusCode;
                    payload = data ?: [NSData data];
                    result = payload.length > connector_response_limit ? 3 : 0;
                } else if ([error.domain isEqual:NSURLErrorDomain] && error.code == NSURLErrorTimedOut) result = 2;
                dispatch_semaphore_signal(done);
            }];
        [task resume];
        if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, (int64_t)((timeout_seconds + 5) * NSEC_PER_SEC)))) {
            [task cancel]; [session invalidateAndCancel]; return 2;
        }
        [session finishTasksAndInvalidate];
        if (result) return result;
        *status = code;
        if (payload.length) {
            uint8_t *copy = malloc(payload.length);
            if (!copy) return 1;
            memcpy(copy, payload.bytes, payload.length);
            *response = copy; *response_length = payload.length;
        }
        return 0;
    }
}

static int connector_keychain_result(OSStatus code) {
    if (code == errSecSuccess) return 0;
    if (code == errSecItemNotFound) return 1;
    if (code == errSecAuthFailed || code == errSecInteractionNotAllowed || code == errSecUserCanceled) return 2;
    return 3;
}
/* prefix is "ct_" or "kc_"; the rest is a lowercase UUID. */
static bool connector_reference_valid(const char *reference, const char *prefix) {
    if (!reference || strnlen(reference, 40) != 39 || strncmp(reference, prefix, 3)) return false;
    for (int i = 3; i < 39; ++i) {
        bool dash = i == 11 || i == 16 || i == 21 || i == 26;
        if (dash ? reference[i] != '-' : !((reference[i] >= '0' && reference[i] <= '9') || (reference[i] >= 'a' && reference[i] <= 'f'))) return false;
    }
    return true;
}
static NSData *connector_binding(const char *binding) {
    if (!binding || !*binding || strnlen(binding, 1025) > 1024) return nil;
    NSData *bytes = [[NSString stringWithUTF8String:binding] dataUsingEncoding:NSUTF8StringEncoding];
    if (!bytes) return nil;
    id value = [NSJSONSerialization JSONObjectWithData:bytes options:0 error:nil];
    return [value isKindOfClass:NSDictionary.class] ? bytes : nil;
}
/* Same policy as the secure sheet: 1-512 ASCII alphanumerics or -_.~ */
static bool connector_stream_key_valid(const uint8_t *secret, size_t length) {
    if (!secret || length < 1 || length > 512) return false;
    for (size_t i = 0; i < length; ++i) {
        uint8_t c = secret[i];
        if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '-' || c == '_' || c == '.' || c == '~')) return false;
    }
    return true;
}
static bool connector_signed_identity(void) {
    SecCodeRef code = NULL; CFDictionaryRef information = NULL;
    OSStatus result = SecCodeCopySelf(kSecCSDefaultFlags, &code);
    if (!result) result = SecCodeCheckValidity(code, kSecCSDefaultFlags, NULL);
    if (!result) result = SecCodeCopySigningInformation(code, kSecCSSigningInformation, &information);
    NSDictionary *attributes = (__bridge NSDictionary *)information;
    NSString *team = attributes[(__bridge id)kSecCodeInfoTeamIdentifier];
    bool valid = !result && [team isKindOfClass:NSString.class] && team.length
        && [attributes[(__bridge id)kSecCodeInfoIdentifier] isEqual:@"local.motive.studio"];
    if (information) CFRelease(information);
    if (code) CFRelease(code);
    return valid;
}
static NSMutableDictionary *connector_query(const char *reference) {
    bool stream = !strncmp(reference, "kc_", 3);
    return [@{(__bridge id)kSecClass: (__bridge id)kSecClassGenericPassword,
        (__bridge id)kSecAttrService: stream ? connector_stream_service : connector_token_service,
        (__bridge id)kSecAttrAccount: @(reference),
        (__bridge id)kSecAttrSynchronizable: @NO} mutableCopy];
}
/* Attributes only: confirms the item exists and carries exactly this binding. */
static int connector_check_binding(const char *reference, NSData *expected) {
    NSMutableDictionary *query = connector_query(reference);
    query[(__bridge id)kSecReturnAttributes] = @YES;
    query[(__bridge id)kSecMatchLimit] = (__bridge id)kSecMatchLimitOne;
    query[(__bridge id)kSecUseAuthenticationUI] = (__bridge id)kSecUseAuthenticationUIFail;
    SecKeychainSetUserInteractionAllowed(false);
    CFTypeRef found = NULL;
    OSStatus code = SecItemCopyMatching((__bridge CFDictionaryRef)query, &found);
    if (code) return connector_keychain_result(code);
    NSData *actual = ((__bridge NSDictionary *)found)[(__bridge id)kSecAttrGeneric];
    int result = [actual isEqual:expected] ? 0 : 5;
    CFRelease(found);
    return result;
}

int motive_connector_secret_store(int kind, const char *binding, const uint8_t *secret,
                                  size_t length, char reference[40]) {
    @autoreleasepool {
        if (!reference) return 4;
        memset(reference, 0, 40);
        NSData *bound = connector_binding(binding);
        if (!bound || !secret || (kind != 0 && kind != 1)) return 4;
        if (kind == 1 ? !connector_stream_key_valid(secret, length) : (length < 1 || length > connector_token_limit)) return 4;
        if (!connector_signed_identity()) return 6;
        NSString *name = [(kind == 1 ? @"kc_" : @"ct_") stringByAppendingString:NSUUID.UUID.UUIDString.lowercaseString];
        NSString *label = kind == 1 ? @"Motive approved RTMPS destination" : @"Motive platform connector";
        SecTrustedApplicationRef application = NULL; SecAccessRef access = NULL;
        OSStatus code = SecTrustedApplicationCreateFromPath(NULL, &application);
        if (!code) code = SecAccessCreate((__bridge CFStringRef)label, (__bridge CFArrayRef)@[(__bridge id)application], &access);
        if (!code) {
            NSMutableDictionary *attributes = connector_query(name.UTF8String);
            attributes[(__bridge id)kSecValueData] = [NSData dataWithBytesNoCopy:(void *)secret length:length freeWhenDone:NO];
            attributes[(__bridge id)kSecAttrGeneric] = bound;
            attributes[(__bridge id)kSecAttrAccess] = (__bridge id)access;
            attributes[(__bridge id)kSecAttrLabel] = label;
            attributes[(__bridge id)kSecUseAuthenticationUI] = (__bridge id)kSecUseAuthenticationUIFail;
            SecKeychainSetUserInteractionAllowed(false);
            code = SecItemAdd((__bridge CFDictionaryRef)attributes, NULL);
        }
        if (access) CFRelease(access);
        if (application) CFRelease(application);
        if (code) return connector_keychain_result(code);
        memcpy(reference, name.UTF8String, 39);
        return 0;
    }
}

int motive_connector_secret_replace(const char *reference, const char *binding,
                                    const uint8_t *secret, size_t length) {
    @autoreleasepool {
        NSData *bound = connector_binding(binding);
        if (!connector_reference_valid(reference, "ct_") || !bound || !secret
            || length < 1 || length > connector_token_limit) return 4;
        int check = connector_check_binding(reference, bound);
        if (check) return check;
        NSDictionary *update = @{(__bridge id)kSecValueData: [NSData dataWithBytesNoCopy:(void *)secret length:length freeWhenDone:NO]};
        return connector_keychain_result(SecItemUpdate((__bridge CFDictionaryRef)connector_query(reference), (__bridge CFDictionaryRef)update));
    }
}

int motive_connector_secret_load(const char *reference, const char *binding,
                                 uint8_t **secret, size_t *length) {
    @autoreleasepool {
        if (!secret || !length) return 4;
        *secret = NULL; *length = 0;
        NSData *bound = connector_binding(binding);
        /* Stream keys ("kc_") are never readable here. */
        if (!connector_reference_valid(reference, "ct_") || !bound) return 4;
        NSMutableDictionary *query = connector_query(reference);
        query[(__bridge id)kSecReturnData] = @YES;
        query[(__bridge id)kSecReturnAttributes] = @YES;
        query[(__bridge id)kSecMatchLimit] = (__bridge id)kSecMatchLimitOne;
        query[(__bridge id)kSecUseAuthenticationUI] = (__bridge id)kSecUseAuthenticationUIFail;
        SecKeychainSetUserInteractionAllowed(false);
        CFTypeRef found = NULL;
        OSStatus code = SecItemCopyMatching((__bridge CFDictionaryRef)query, &found);
        if (code) return connector_keychain_result(code);
        NSDictionary *item = (__bridge NSDictionary *)found;
        NSData *data = item[(__bridge id)kSecValueData];
        NSData *actual = item[(__bridge id)kSecAttrGeneric];
        int result = (![data isKindOfClass:NSData.class] || data.length < 1 || data.length > connector_token_limit) ? 3
            : (![actual isEqual:bound] ? 5 : 0);
        if (!result) {
            uint8_t *copy = malloc(data.length);
            if (!copy) result = 3;
            else { memcpy(copy, data.bytes, data.length); *secret = copy; *length = data.length; }
        }
        CFRelease(found);
        return result;
    }
}

int motive_connector_secret_delete(const char *reference, const char *binding) {
    @autoreleasepool {
        NSData *bound = connector_binding(binding);
        if (!(connector_reference_valid(reference, "ct_") || connector_reference_valid(reference, "kc_")) || !bound) return 4;
        int check = connector_check_binding(reference, bound);
        if (check) return check;
        return connector_keychain_result(SecItemDelete((__bridge CFDictionaryRef)connector_query(reference)));
    }
}
