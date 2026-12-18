#ifndef SCANBRO_H
#define SCANBRO_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct ScanBroSession ScanBroSession;

typedef struct ScanBroFrameReport {
    uint32_t new_scans_appended;
    uint32_t total_scans;
    uint32_t candidate_obb_count;
    float exposure_bias_ev;
    uint8_t bracket_alternate_ev;
    uint8_t trigger_focus_sweep;
    int8_t prefer_macro_lens;
    float torch_level;
    uint8_t request_high_res_crop;
    uint8_t roi_valid;
    float roi_x;
    float roi_y;
    float roi_w;
    float roi_h;
} ScanBroFrameReport;

ScanBroSession *scanbro_session_create(void);
void scanbro_session_destroy(ScanBroSession *session);

void scanbro_set_xray_enabled(ScanBroSession *session, uint8_t enabled);
void scanbro_set_dedup_policy(ScanBroSession *session, uint8_t policy, uint64_t cooldown_ms);
void scanbro_set_paused(ScanBroSession *session, uint8_t paused);
void scanbro_set_pick_mode(ScanBroSession *session, uint8_t tap_to_pick);
void scanbro_set_crosshair_mode(ScanBroSession *session, uint8_t enabled);
void scanbro_set_scan_region(
    ScanBroSession *session,
    float x,
    float y,
    float width,
    float height,
    float laser_angle_rad
);

ScanBroFrameReport scanbro_process_luma_frame(
    ScanBroSession *session,
    const uint8_t *luma_ptr,
    uint32_t width,
    uint32_t height,
    size_t stride,
    uint64_t timestamp_ms,
    float mean_luma,
    float iso
);

char *scanbro_decode_still_rgb(
    ScanBroSession *session,
    const uint8_t *rgb_ptr,
    uint32_t width,
    uint32_t height,
    size_t rgb_stride,
    uint64_t timestamp_ms,
    uint8_t auto_append
);

char *scanbro_last_frame_json(const ScanBroSession *session);

uint8_t scanbro_buffer_append_manual(
    ScanBroSession *session,
    const char *payload,
    const char *symbology,
    uint64_t timestamp_ms
);
uint8_t scanbro_buffer_undo(ScanBroSession *session);
uint8_t scanbro_buffer_redo(ScanBroSession *session);
uint8_t scanbro_buffer_can_undo(const ScanBroSession *session);
uint8_t scanbro_buffer_can_redo(const ScanBroSession *session);
void scanbro_buffer_clear(ScanBroSession *session);
void scanbro_buffer_apply_manual_edit(
    ScanBroSession *session,
    const char *utf8_text,
    uint64_t timestamp_ms
);
char *scanbro_buffer_copy_text(const ScanBroSession *session);
char *scanbro_buffer_export_csv(const ScanBroSession *session);
char *scanbro_buffer_export_json(const ScanBroSession *session);
void scanbro_string_free(char *ptr);

#ifdef __cplusplus
}
#endif

#endif /* SCANBRO_H */
