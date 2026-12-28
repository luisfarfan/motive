/* H23 video filter chains. One strong reference per attached filter; the
 * camera frame monitor is not part of a chain and is never reordered away. */
#define MOTIVE_MAX_FILTERS 8
typedef struct {
    obs_source_t *filter;
    char id[64],type[32];
    char *settings;   /* settings JSON last handed to libobs */
    bool enabled;
} visual_filter;
