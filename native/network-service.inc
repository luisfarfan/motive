/* H23: what each protocol needs from a service. The secret keeps one meaning per
 * protocol: RTMPS stream key, SRT AES passphrase (never sent), WHIP bearer token. */
struct local_service { obs_data_t *settings; char *key; size_t key_size; char stream_id[257]; };
static const char *network_protocol(const char *url) {
    if(!strncmp(url,"srt://",6))return "SRT";
    if(!strncmp(url,"https://",8) || !strncmp(url,"http://",7))return "WHIP";
    return !strncmp(url,"rtmps://",8) ? "RTMPS":"RTMP";
}
static bool loopback_url_valid(const char *url) {
    static const char *forms[][2]={{"rtmp://127.0.0.1:","/live"},{"rtmps://127.0.0.1:","/live"},
        {"srt://127.0.0.1:",""},{"http://127.0.0.1:","/live"}};
    for(size_t i=0;i<sizeof(forms)/sizeof(forms[0]);i++) {
        size_t length=strlen(forms[i][0]);
        if(strncmp(url,forms[i][0],length))continue;
        char *end=NULL;long port=strtol(url+length,&end,10);
        return port>=1024 && port<=65535 && end && !strcmp(end,forms[i][1]);
    }
    return false;
}
static const char *network_connect_info(struct local_service *data,uint32_t type) {
    const char *url=obs_data_get_string(data->settings,"server"),*protocol=network_protocol(url);
    if(type==OBS_SERVICE_CONNECT_INFO_SERVER_URL)return url;
    if(!strcmp(protocol,"SRT")) {
        if(type==OBS_SERVICE_CONNECT_INFO_STREAM_ID)return data->stream_id[0] ? data->stream_id:"motive";
        return type==OBS_SERVICE_CONNECT_INFO_ENCRYPT_PASSPHRASE ? data->key:NULL;
    }
    if(!strcmp(protocol,"WHIP")) /* OBS builds a std::string from this: never NULL */
        return type==OBS_SERVICE_CONNECT_INFO_BEARER_TOKEN ? (data->key ?: ""):NULL;
    return type==OBS_SERVICE_CONNECT_INFO_STREAM_ID ? (data->key ?: "motive"):NULL;
}
/* Rebuilds the only URL that a reviewed binding authorizes. */
static NSString *approved_binding_url(NSDictionary *value) {
    NSString *protocol=value[@"protocol"],*host=value[@"host"],*application=value[@"application"];
    NSNumber *port=value[@"port"];
    if(![protocol isKindOfClass:NSString.class] || ![host isKindOfClass:NSString.class] ||
       ![application isKindOfClass:NSString.class] || ![port isKindOfClass:NSNumber.class])return nil;
    NSString *authority=[host containsString:@":"] ? [NSString stringWithFormat:@"[%@]",host]:host;
    if([protocol isEqual:@"rtmps"])return [NSString stringWithFormat:@"rtmps://%@:%@%@",authority,port,application];
    if([protocol isEqual:@"whip"])return [NSString stringWithFormat:@"https://%@:%@%@",authority,port,application];
    /* The application travels as the SRT stream ID, not in the URL. */
    if([protocol isEqual:@"srt"])return [NSString stringWithFormat:@"srt://%@:%@",authority,port];
    return nil;
}
