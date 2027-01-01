/*
 * Narrow native-video shim. Rust never constructs an FFmpeg structure: compile
 * against the actual 7.x ABI headers and validate shared-library major versions.
 * Only an owned in-memory byte buffer is accepted. No paths, URL protocols,
 * external data references, hardware decoding or process launching. Optional
 * AAC audio is converted only into bounded signed 48kHz stereo PCM.
 */
#include <errno.h>
#include <stdint.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#include <libavformat/avformat.h>
#include <libavcodec/avcodec.h>
#include <libavutil/display.h>
#include <libavutil/avutil.h>
#include <libavutil/dict.h>
#include <libavutil/error.h>
#include <libavutil/frame.h>
#include <libavutil/mem.h>
#include <libavutil/log.h>
#include <libavutil/channel_layout.h>
#include <libswscale/swscale.h>
#include <libswresample/swresample.h>

#if LIBAVFORMAT_VERSION_MAJOR != 61 || LIBAVCODEC_VERSION_MAJOR != 61 || LIBAVUTIL_VERSION_MAJOR != 59 || LIBSWSCALE_VERSION_MAJOR != 8 || LIBSWRESAMPLE_VERSION_MAJOR != 5
#error "native-video requires verified FFmpeg 7.x major ABIs"
#endif
#define SIZE_LIMIT (8u * 1024u * 1024u)
#define INPUT_BUDGET (96u * 1024u * 1024u)
#define WIDTH_LIMIT 1280
#define HEIGHT_LIMIT 720
#define DURATION_LIMIT_US (600LL * AV_TIME_BASE)
#define FRAME_LIMIT 36000
#define PACKET_LIMIT 160000
#define PCM_RATE 48000
#define PCM_LIMIT 8192
/* Private results, not guessed FFmpeg error numbers or library types. */
enum {
    SEDGE_BAD_CONTAINER = -1,
    SEDGE_UNSUPPORTED_STREAM = -2,
    SEDGE_RESOURCE_LIMIT = -3,
    SEDGE_DECODE_FAILED = -4,
    SEDGE_SEEK_FAILED = -5,
    SEDGE_ABI = -6,
};

typedef struct {
    const uint8_t *bytes;
    size_t len, pos, read_bytes;
    unsigned denied_opens;
    int read_failed;
    struct timespec deadline;
} Source;

typedef struct {
    Source input;
    AVFormatContext *format;
    AVIOContext *io;
    AVCodecContext *decoder, *audio;
    int video_index, audio_index;
    SwrContext *resampler;
    AVRational audio_tb;
    int audio_rate, audio_channels;
    int64_t audio_total, audio_next_input, audio_next_out;
    AVPacket *packet;
    AVFrame *frame, *bgra;
    struct SwsContext *scale;
    int width, height;
    AVRational timebase;
    int64_t start_pts, duration_us, video_duration_us, last_pts;
    unsigned frames, packets;
    int receiving, demux_eof, video_drained, audio_drained, swr_drained;
} Video;

int sedge_video_available(void) {
    return (avformat_version() >> 16) == 61 &&
           (avcodec_version() >> 16) == 61 &&
           (avutil_version() >> 16) == 59 &&
           (swscale_version() >> 16) == 8 &&
           (swresample_version() >> 16) == 5;
}

static int set_deadline(Source *s) {
    if (clock_gettime(CLOCK_MONOTONIC, &s->deadline)) return -1;
    s->deadline.tv_sec += 5;
    return 0;
}
static int expired(void *opaque) {
    const Source *s = opaque;
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now)) return 1;
    return now.tv_sec > s->deadline.tv_sec ||
        (now.tv_sec == s->deadline.tv_sec && now.tv_nsec > s->deadline.tv_nsec);
}
static int read_memory(void *opaque, uint8_t *dst, int size) {
    Source *s = opaque;
    if (size <= 0 || expired(s)) {
        s->read_failed = 1;
        return AVERROR(EIO);
    }
    if (s->pos >= s->len) return AVERROR_EOF;
    size_t n = (size_t)size;
    if (n > s->len - s->pos) n = s->len - s->pos;
    if (n > INPUT_BUDGET - s->read_bytes) {
        s->read_failed = 1;
        return AVERROR(EFBIG);
    }
    memcpy(dst, s->bytes + s->pos, n);
    s->pos += n;
    s->read_bytes += n;
    return (int)n;
}
static int64_t seek_memory(void *opaque, int64_t offset, int whence) {
    Source *s = opaque;
    if (expired(s)) return AVERROR(EIO);
    if (whence == AVSEEK_SIZE) return (int64_t)s->len;
    int64_t base;
    switch (whence & ~AVSEEK_FORCE) {
    case SEEK_SET: base = 0; break;
    case SEEK_CUR: base = (int64_t)s->pos; break;
    case SEEK_END: base = (int64_t)s->len; break;
    default: return AVERROR(EINVAL);
    }
    if (offset < -base || offset > (int64_t)s->len - base) return AVERROR(EINVAL);
    s->pos = (size_t)(base + offset);
    return (int64_t)s->pos;
}
static int deny_secondary(AVFormatContext *f, AVIOContext **io, const char *url,
                          int flags, AVDictionary **options) {
    (void)url; (void)flags; (void)options;
    Source *s = f->opaque;
    if (s) s->denied_opens++;
    if (io) *io = NULL;
    return AVERROR(EACCES);
}
static int allowed_ftyp(const uint8_t *p, size_t n) {
    if (!p || n < 16 || n > SIZE_LIMIT || memcmp(p + 4, "ftyp", 4)) return 0;
    uint32_t box = ((uint32_t)p[0] << 24) | ((uint32_t)p[1] << 16) |
        ((uint32_t)p[2] << 8) | p[3];
    if (box < 16 || box > n || box > 4096) return 0;
    return !memcmp(p + 8, "isom", 4) || !memcmp(p + 8, "mp41", 4) ||
        !memcmp(p + 8, "mp42", 4) || !memcmp(p + 8, "avc1", 4);
}

void sedge_video_close(Video *p) {
    if (!p) return;
    av_packet_free(&p->packet);
    av_frame_free(&p->frame);
    av_frame_free(&p->bgra);
    avcodec_free_context(&p->decoder);
    avcodec_free_context(&p->audio);
    swr_free(&p->resampler);
    if (p->format) avformat_close_input(&p->format);
    if (p->io) {
        av_freep(&p->io->buffer);
        avio_context_free(&p->io);
    }
    sws_freeContext(p->scale);
    av_free(p);
}

static int open_local_mov(Video *p, const uint8_t *bytes, size_t size, int max_streams, const char *codecs) {
    p->input.bytes = bytes; p->input.len = size;
    if (set_deadline(&p->input)) return SEDGE_DECODE_FAILED;
    uint8_t *buf = av_malloc(32768);
    if (!buf) return SEDGE_RESOURCE_LIMIT;
    p->io = avio_alloc_context(buf, 32768, 0, &p->input, read_memory, NULL, seek_memory);
    if (!p->io) { av_free(buf); return SEDGE_RESOURCE_LIMIT; }
    p->io->seekable = AVIO_SEEKABLE_NORMAL;
    p->format = avformat_alloc_context();
    if (!p->format) return SEDGE_RESOURCE_LIMIT;
    p->format->pb = p->io;
    p->format->flags |= AVFMT_FLAG_CUSTOM_IO;
    p->format->opaque = &p->input;
    p->format->io_open = deny_secondary;
    p->format->interrupt_callback = (AVIOInterruptCB){ expired, &p->input };
    p->format->max_streams = max_streams;
    p->format->max_index_size = 512 * 1024;
    p->format->max_picture_buffer = WIDTH_LIMIT * HEIGHT_LIMIT * 4;
    p->format->probesize = 32768;
    p->format->max_analyze_duration = 0;
    p->format->error_recognition = AV_EF_EXPLODE;
    AVDictionary *opts = NULL;
    int r = av_dict_set(&opts, "protocol_whitelist", "sedge-memory-only-no-url", 0);
    if (r >= 0) r = av_dict_set(&opts, "format_whitelist", "mov", 0);
    if (r >= 0) r = av_dict_set(&opts, "codec_whitelist", codecs, 0);
    if (r >= 0) r = av_dict_set(&opts, "enable_drefs", "0", 0);
    if (r >= 0) r = av_dict_set(&opts, "use_absolute_path", "0", 0);
    const AVInputFormat *mov = av_find_input_format("mov");
    if (r >= 0 && mov) r = avformat_open_input(&p->format, NULL, mov, &opts);
    else if (r >= 0) r = AVERROR_INVALIDDATA;
    if (r >= 0 && av_dict_count(opts)) r = AVERROR_INVALIDDATA;
    av_dict_free(&opts);
    if (r < 0 || p->input.denied_opens) return SEDGE_UNSUPPORTED_STREAM;
    return 0;
}
static int open_mp4_tracks(Video *p, const uint8_t *bytes, size_t size) {
    int result = open_local_mov(p, bytes, size, 2, "h264,aac");
    if (result != 0) return result;
    // The MP4 header provides codec parameters. Do not run stream-probing
    // decoders before imposing resource and codec restrictions.
    if (p->format->nb_streams < 1 || p->format->nb_streams > 2)
        return SEDGE_UNSUPPORTED_STREAM;
    p->video_index = -1; p->audio_index = -1;
    for (unsigned i = 0; i < p->format->nb_streams; i++) {
        AVStream *stream = p->format->streams[i];
        if (!stream || !stream->codecpar) return SEDGE_UNSUPPORTED_STREAM;
        AVCodecParameters *q = stream->codecpar;
        if (q->codec_type == AVMEDIA_TYPE_VIDEO && q->codec_id == AV_CODEC_ID_H264 && p->video_index < 0)
            p->video_index = (int)i;
        else if (q->codec_type == AVMEDIA_TYPE_AUDIO && q->codec_id == AV_CODEC_ID_AAC && p->audio_index < 0)
            p->audio_index = (int)i;
        else return SEDGE_UNSUPPORTED_STREAM;
    }
    if (p->video_index < 0) return SEDGE_UNSUPPORTED_STREAM;
    AVStream *st = p->format->streams[p->video_index];
    AVCodecParameters *par = st->codecpar;
    if (!par || par->codec_type != AVMEDIA_TYPE_VIDEO || par->codec_id != AV_CODEC_ID_H264 ||
        (st->disposition & AV_DISPOSITION_ATTACHED_PIC))
        return SEDGE_UNSUPPORTED_STREAM;
    if (par->width <= 0 || par->width > WIDTH_LIMIT || par->height <= 0 ||
        par->height > HEIGHT_LIMIT || st->time_base.num <= 0 || st->time_base.den <= 0 ||
        st->duration <= 0 || st->start_time < 0 || st->nb_frames < 0 ||
        st->nb_frames > FRAME_LIMIT || par->extradata_size <= 0 ||
        par->extradata_size > 65536)
        return SEDGE_RESOURCE_LIMIT;
    p->width = par->width; p->height = par->height;
    p->timebase = st->time_base; p->start_pts = st->start_time;
    p->video_duration_us = av_rescale_q(st->duration, p->timebase, AV_TIME_BASE_Q);
    p->duration_us = p->video_duration_us;
    if (p->duration_us <= 0 || p->duration_us > DURATION_LIMIT_US) return SEDGE_RESOURCE_LIMIT;
    if (st->avg_frame_rate.num > 0 && st->avg_frame_rate.den > 0 &&
        av_q2d(st->avg_frame_rate) > 60.0) return SEDGE_RESOURCE_LIMIT;
    p->audio_next_input = -1; p->audio_next_out = -1;
    if (p->audio_index >= 0) {
        AVStream *a = p->format->streams[p->audio_index];
        AVCodecParameters *ap = a->codecpar;
        // Supported audible subset: two zero-based, closely aligned timelines,
        // one standard AAC mono/stereo stream, no hidden stream selection.
        if (p->start_pts != 0 || a->start_time != 0 || a->duration <= 0 ||
            a->time_base.num <= 0 || a->time_base.den <= 0 ||
            ap->sample_rate < 16000 || ap->sample_rate > 96000 ||
            ap->ch_layout.nb_channels < 1 || ap->ch_layout.nb_channels > 2 ||
            !av_channel_layout_check(&ap->ch_layout) ||
            ap->extradata_size <= 0 || ap->extradata_size > 65536)
            return SEDGE_UNSUPPORTED_STREAM;
        p->audio_tb = a->time_base;
        p->audio_rate = ap->sample_rate;
        p->audio_channels = ap->ch_layout.nb_channels;
        p->audio_total = av_rescale_q(a->duration, a->time_base, (AVRational){1, PCM_RATE});
        if (p->audio_total <= 0 || p->audio_total > 600LL * PCM_RATE)
            return SEDGE_RESOURCE_LIMIT;
        p->duration_us = av_rescale_q(p->audio_total, (AVRational){1, PCM_RATE}, AV_TIME_BASE_Q);
        int64_t difference = p->duration_us - p->video_duration_us;
        if (difference < -40000 || difference > 40000)
            return SEDGE_UNSUPPORTED_STREAM;
    }
    return 0;
}

/* Playback may allocate decoded pixels and PCM only after the shared
 * demux/track limits have been verified. The upload inspector below never
 * enters this function. */
static int open_video(Video *p, const uint8_t *bytes, size_t size) {
    int r = open_mp4_tracks(p, bytes, size);
    if (r != 0) return r;
    AVStream *st = p->format->streams[p->video_index];
    AVCodecParameters *par = st->codecpar;
    const AVCodec *decoder = avcodec_find_decoder_by_name("h264");
    if (!decoder || decoder->id != AV_CODEC_ID_H264) return SEDGE_UNSUPPORTED_STREAM;
    p->decoder = avcodec_alloc_context3(decoder);
    if (!p->decoder) return SEDGE_RESOURCE_LIMIT;
    if (avcodec_parameters_to_context(p->decoder, par) < 0) return SEDGE_DECODE_FAILED;
    p->decoder->max_pixels = WIDTH_LIMIT * HEIGHT_LIMIT;
    p->decoder->thread_count = 1;
    p->decoder->err_recognition = AV_EF_EXPLODE;
    p->decoder->pkt_timebase = p->timebase;
    if (avcodec_open2(p->decoder, decoder, NULL) < 0) return SEDGE_DECODE_FAILED;
    if (p->audio_index >= 0) {
        AVCodecParameters *ap = p->format->streams[p->audio_index]->codecpar;
        const AVCodec *ac = avcodec_find_decoder_by_name("aac");
        if (!ac || ac->id != AV_CODEC_ID_AAC) return SEDGE_UNSUPPORTED_STREAM;
        p->audio = avcodec_alloc_context3(ac);
        if (!p->audio) return SEDGE_RESOURCE_LIMIT;
        if (avcodec_parameters_to_context(p->audio, ap) < 0) return SEDGE_DECODE_FAILED;
        p->audio->thread_count = 1;
        p->audio->max_samples = 4096;
        p->audio->err_recognition = AV_EF_EXPLODE;
        p->audio->pkt_timebase = p->audio_tb;
        if (avcodec_open2(p->audio, ac, NULL) < 0) return SEDGE_DECODE_FAILED;
    }
    p->packet = av_packet_alloc();
    p->frame = av_frame_alloc();
    p->bgra = av_frame_alloc();
    if (!p->packet || !p->frame || !p->bgra) return SEDGE_RESOURCE_LIMIT;
    p->bgra->format = AV_PIX_FMT_BGRA;
    p->bgra->width = p->width; p->bgra->height = p->height;
    if (av_frame_get_buffer(p->bgra, 32) < 0) return SEDGE_RESOURCE_LIMIT;
    p->last_pts = -1;
    return 0;
}

/* For upload only: verify the native encoded geometry, not transformed display
 * pixels. Reject explicit nonidentity orientation and nonsquare samples in
 * this first slice rather than inventing a displayed width/height. */
static int upload_geometry(const AVStream *st) {
    const AVCodecParameters *par = st->codecpar;
    const AVPacketSideData *side = av_packet_side_data_get(par->coded_side_data,
        par->nb_coded_side_data, AV_PKT_DATA_DISPLAYMATRIX);
    if (side) {
        int32_t matrix[9], identity[9];
        if (!side->data || side->size != sizeof(matrix)) return 0;
        memcpy(matrix, side->data, sizeof(matrix));
        av_display_rotation_set(identity, 0.0);
        if (memcmp(matrix, identity, sizeof(matrix))) return 0;
    }
    const AVRational ratios[2] = { st->sample_aspect_ratio, par->sample_aspect_ratio };
    for (unsigned i = 0; i < 2; i++) {
        if (ratios[i].num < 0 || ratios[i].den < 0 ||
            (ratios[i].num > 0 && ratios[i].num != ratios[i].den)) return 0;
    }
    return 1;
}

/* ISO MP4 H.264 samples are length-prefixed NALs. Verify framing and bounds
 * without running a bitstream decoder. This is not a claim of full decode
 * validity; TDLib still owns the actual send result. */
static int framed_avc_sample(const AVPacket *packet, unsigned length_size) {
    const uint8_t *data = packet->data;
    size_t size = (size_t)packet->size, pos = 0;
    unsigned count = 0;
    if (!data || (length_size != 1 && length_size != 2 && length_size != 4)) return 0;
    while (pos < size) {
        if (++count > 65536 || length_size > size - pos) return 0;
        uint32_t length = 0;
        for (unsigned i = 0; i < length_size; i++) length = (length << 8) | data[pos++];
        if (!length || length > size - pos || (data[pos] & 0x80) ||
            !(data[pos] & 0x1f) || (data[pos] & 0x1f) > 23) return 0;
        pos += length;
    }
    return count > 0 && pos == size;
}

int sedge_video_inspect(const uint8_t *bytes, size_t size, uint32_t *width,
                        uint32_t *height, uint64_t *duration, uint32_t *has_audio) {
    if (!width || !height || !duration || !has_audio) return SEDGE_DECODE_FAILED;
    *width = *height = *has_audio = 0;
    *duration = 0;
    if (!sedge_video_available()) return SEDGE_ABI;
    av_log_set_level(AV_LOG_QUIET);
    if (!allowed_ftyp(bytes, size)) return SEDGE_BAD_CONTAINER;
    Video *p = av_mallocz(sizeof(*p));
    if (!p) return SEDGE_RESOURCE_LIMIT;
    int result = open_mp4_tracks(p, bytes, size);
    if (result != 0) goto done;
    const AVStream *st = p->format->streams[p->video_index];
    const AVCodecParameters *par = st->codecpar;
    if (!upload_geometry(st) || par->extradata_size < 7 ||
        par->extradata[0] != 1) {
        result = SEDGE_UNSUPPORTED_STREAM;
        goto done;
    }
    unsigned length_size = (par->extradata[4] & 3u) + 1u;
    if (length_size == 3) { result = SEDGE_UNSUPPORTED_STREAM; goto done; }
    p->packet = av_packet_alloc();
    if (!p->packet) { result = SEDGE_RESOURCE_LIMIT; goto done; }
    uint64_t video_packets = 0, audio_packets = 0;
    for (;;) {
        if (expired(&p->input) || p->input.read_failed || p->input.denied_opens) {
            result = SEDGE_RESOURCE_LIMIT; goto done;
        }
        int r = av_read_frame(p->format, p->packet);
        if (r == AVERROR_EOF) break;
        if (r < 0) { result = SEDGE_DECODE_FAILED; goto done; }
        const AVPacket *pkt = p->packet;
        if (++p->packets > PACKET_LIMIT || pkt->size <= 0 ||
            pkt->size > 1024 * 1024 || (pkt->flags & AV_PKT_FLAG_CORRUPT) ||
            pkt->pos < 0 || (uint64_t)pkt->pos > size ||
            (uint64_t)pkt->size > size - (uint64_t)pkt->pos) {
            result = SEDGE_RESOURCE_LIMIT; goto done;
        }
        if (pkt->stream_index == p->video_index) {
            if (++video_packets > FRAME_LIMIT || !framed_avc_sample(pkt, length_size)) {
                result = SEDGE_DECODE_FAILED; goto done;
            }
        } else if (p->audio_index >= 0 && pkt->stream_index == p->audio_index) {
            audio_packets++;
        } else {
            result = SEDGE_UNSUPPORTED_STREAM; goto done;
        }
        av_packet_unref(p->packet);
    }
    if (expired(&p->input) || p->input.read_failed || p->input.denied_opens ||
        !video_packets || (st->nb_frames > 0 && video_packets != (uint64_t)st->nb_frames) ||
        (p->audio_index >= 0 && !audio_packets)) {
        result = SEDGE_DECODE_FAILED; goto done;
    }
    *width = (uint32_t)p->width;
    *height = (uint32_t)p->height;
    *duration = (uint64_t)(p->duration_us > p->video_duration_us ?
        p->duration_us : p->video_duration_us);
    *has_audio = p->audio_index >= 0;
done:
    sedge_video_close(p);
    return result;
}

int sedge_video_open(const uint8_t *bytes, size_t size, Video **out,
                     uint32_t *width, uint32_t *height, uint64_t *duration, uint64_t *audio_frames) {
    if (!out || !width || !height || !duration || !audio_frames) return SEDGE_DECODE_FAILED;
    *out = NULL;
    if (!sedge_video_available()) return SEDGE_ABI;
    /* An untrusted container must never put path or metadata text in logs. */
    av_log_set_level(AV_LOG_QUIET);
    if (!allowed_ftyp(bytes, size)) return SEDGE_BAD_CONTAINER;
    Video *p = av_mallocz(sizeof(*p));
    if (!p) return SEDGE_RESOURCE_LIMIT;
    int r = open_video(p, bytes, size);
    if (r != 0) { sedge_video_close(p); return r; }
    *out = p;
    *width = (uint32_t)p->width; *height = (uint32_t)p->height;
    *duration = (uint64_t)p->duration_us;
    *audio_frames = (uint64_t)p->audio_total;
    return 0;
}

/* Ordinary AAC-LC/M4A audio, independent of video and device output.
 * The exact existing memory-only MOV demux boundary is reused with a
 * one-stream AAC whitelist. No probe decoder, URI, or album-art track. */
int sedge_m4a_open(const uint8_t *bytes, size_t size, Video **out, uint64_t *frames) {
    if (!out || !frames) return SEDGE_DECODE_FAILED;
    *out = NULL; *frames = 0;
    if (!sedge_video_available()) return SEDGE_ABI;
    av_log_set_level(AV_LOG_QUIET);
    if (!bytes || size < 16 || size > SIZE_LIMIT || memcmp(bytes + 4, "ftyp", 4))
        return SEDGE_BAD_CONTAINER;
    uint32_t box = ((uint32_t)bytes[0] << 24) | ((uint32_t)bytes[1] << 16) |
        ((uint32_t)bytes[2] << 8) | bytes[3];
    if (box < 16 || box > size || box > 4096 ||
        (memcmp(bytes + 8, "M4A ", 4) && !allowed_ftyp(bytes, size)))
        return SEDGE_BAD_CONTAINER;
    Video *p = av_mallocz(sizeof(*p));
    if (!p) return SEDGE_RESOURCE_LIMIT;
    p->video_index = -1; p->audio_index = 0;
    int r = open_local_mov(p, bytes, size, 1, "aac");
    if (r != 0) goto failed;
    r = SEDGE_UNSUPPORTED_STREAM;
    if (p->format->nb_streams != 1) goto failed;
    AVStream *a = p->format->streams[0];
    AVCodecParameters *ap = a->codecpar;
    if (!ap || ap->codec_type != AVMEDIA_TYPE_AUDIO || ap->codec_id != AV_CODEC_ID_AAC ||
        a->start_time != 0 || a->duration <= 0 || a->time_base.num <= 0 || a->time_base.den <= 0 ||
        a->nb_frames < 0 || a->nb_frames > PACKET_LIMIT ||
        ap->sample_rate < 16000 || ap->sample_rate > 96000 ||
        ap->ch_layout.nb_channels < 1 || ap->ch_layout.nb_channels > 2 ||
        !av_channel_layout_check(&ap->ch_layout) ||
        ap->extradata_size < 2 || ap->extradata_size > 65536 ||
        // AudioSpecificConfig object type must be ordinary AAC-LC.
        (ap->extradata[0] >> 3) != 2)
        goto failed;
    p->audio_tb = a->time_base;
    p->audio_rate = ap->sample_rate;
    p->audio_channels = ap->ch_layout.nb_channels;
    p->audio_total = av_rescale_q(a->duration, a->time_base, (AVRational){1, PCM_RATE});
    if (p->audio_total <= 0 || p->audio_total > 120LL * PCM_RATE) {
        r = SEDGE_RESOURCE_LIMIT; goto failed;
    }
    p->audio_next_input = -1; p->audio_next_out = -1;
    const AVCodec *ac = avcodec_find_decoder_by_name("aac");
    if (!ac || ac->id != AV_CODEC_ID_AAC) goto failed;
    r = SEDGE_RESOURCE_LIMIT;
    p->audio = avcodec_alloc_context3(ac);
    p->packet = av_packet_alloc();
    p->frame = av_frame_alloc();
    if (!p->audio || !p->packet || !p->frame) goto failed;
    r = SEDGE_DECODE_FAILED;
    if (avcodec_parameters_to_context(p->audio, ap) < 0) goto failed;
    p->audio->thread_count = 1;
    p->audio->max_samples = 4096;
    p->audio->err_recognition = AV_EF_EXPLODE;
    p->audio->pkt_timebase = p->audio_tb;
    if (avcodec_open2(p->audio, ac, NULL) < 0) goto failed;
    *frames = (uint64_t)p->audio_total;
    *out = p;
    return 0;
failed:
    sedge_video_close(p);
    return r;
}

static int convert_frame(Video *p, uint8_t *out, size_t len, uint64_t *pts) {
    AVFrame *f = p->frame;
    if (++p->frames > FRAME_LIMIT || expired(&p->input) || f->decode_error_flags ||
        f->width != p->width || f->height != p->height || f->format != AV_PIX_FMT_YUV420P ||
        f->best_effort_timestamp == AV_NOPTS_VALUE ||
        f->best_effort_timestamp < p->start_pts)
        return SEDGE_DECODE_FAILED;
    int64_t t = av_rescale_q(f->best_effort_timestamp - p->start_pts,
                             p->timebase, AV_TIME_BASE_Q);
    if (t < 0 || t >= p->video_duration_us || t >= p->duration_us || t <= p->last_pts ||
        (p->last_pts >= 0 && t - p->last_pts < 8000)) return SEDGE_RESOURCE_LIMIT;
    p->last_pts = t;
    size_t stride = (size_t)p->width * 4;
    if (len != stride * (size_t)p->height) return SEDGE_RESOURCE_LIMIT;
    p->scale = sws_getCachedContext(p->scale, p->width, p->height, AV_PIX_FMT_YUV420P,
                                   p->width, p->height, AV_PIX_FMT_BGRA,
                                   SWS_BILINEAR, NULL, NULL, NULL);
    if (!p->scale || av_frame_make_writable(p->bgra) < 0) return SEDGE_RESOURCE_LIMIT;
    if (sws_scale(p->scale, (const uint8_t *const *)f->data, f->linesize,
                  0, p->height, p->bgra->data, p->bgra->linesize) != p->height)
        return SEDGE_DECODE_FAILED;
    if (p->bgra->linesize[0] < (int)stride) return SEDGE_DECODE_FAILED;
    for (int y = 0; y < p->height; y++)
        memcpy(out + (size_t)y * stride,
               p->bgra->data[0] + (size_t)y * p->bgra->linesize[0], stride);
    *pts = (uint64_t)t;
    av_frame_unref(f);
    return 1;
}

// An output item is either 1=BGRA frame, 2=actual stereo PCM chunk,
// 0=end, or negative error. Internal 3 means input was consumed without PCM
// while the resampler filled its bounded filter delay.
static int write_pcm(Video *p, int16_t *pcm, size_t capacity,
                     const uint8_t **input, int samples,
                     uint64_t *start, uint32_t *count) {
    if (capacity != PCM_LIMIT || !p->resampler) return SEDGE_DECODE_FAILED;
    int64_t delay = swr_get_delay(p->resampler, p->audio_rate);
    if (delay < 0 || delay > 8192) return SEDGE_RESOURCE_LIMIT;
    int64_t needed = av_rescale_rnd(delay + samples, PCM_RATE, p->audio_rate, AV_ROUND_UP);
    if (needed < 0 || needed > PCM_LIMIT) return SEDGE_RESOURCE_LIMIT;
    uint8_t *dst[] = { (uint8_t *)pcm };
    int n = swr_convert(p->resampler, dst, (int)capacity, input, samples);
    if (n < 0 || n > PCM_LIMIT || p->audio_next_out < 0 ||
        p->audio_next_out > p->audio_total) return SEDGE_DECODE_FAILED;
    int64_t remaining = p->audio_total - p->audio_next_out;
    if (n > remaining) n = (int)remaining; // trim AAC end padding beyond declared edit.
    if (!n) return 3;
    *start = (uint64_t)p->audio_next_out;
    *count = (uint32_t)n;
    p->audio_next_out += n;
    return 2;
}
static int convert_audio(Video *p, int16_t *pcm, size_t capacity,
                         uint64_t *start, uint32_t *count) {
    AVFrame *f = p->frame;
    if (expired(&p->input) || f->decode_error_flags || f->sample_rate != p->audio_rate ||
        f->ch_layout.nb_channels != p->audio_channels || f->format != AV_SAMPLE_FMT_FLTP ||
        f->nb_samples <= 0 || f->nb_samples > 2048 ||
        f->best_effort_timestamp == AV_NOPTS_VALUE || f->best_effort_timestamp < 0)
        return SEDGE_DECODE_FAILED;
    AVChannelLayout expected;
    av_channel_layout_default(&expected, p->audio_channels);
    int layout_ok = av_channel_layout_compare(&f->ch_layout, &expected) == 0;
    av_channel_layout_uninit(&expected);
    if (!layout_ok) return SEDGE_UNSUPPORTED_STREAM;
    int64_t input_pos = av_rescale_q(f->best_effort_timestamp, p->audio_tb,
                                     (AVRational){1, p->audio_rate});
    if (input_pos < 0 || input_pos > 601LL*p->audio_rate) return SEDGE_RESOURCE_LIMIT;
    if (p->audio_next_input < 0) {
        p->audio_next_input = input_pos;
        p->audio_next_out = av_rescale_q(input_pos, (AVRational){1,p->audio_rate},
                                          (AVRational){1,PCM_RATE});
    }
    if (input_pos != p->audio_next_input) return SEDGE_DECODE_FAILED;
    p->audio_next_input += f->nb_samples;
    if (!p->resampler) {
        AVChannelLayout stereo = AV_CHANNEL_LAYOUT_STEREO;
        if (swr_alloc_set_opts2(&p->resampler, &stereo, AV_SAMPLE_FMT_S16, PCM_RATE,
                                &f->ch_layout, AV_SAMPLE_FMT_FLTP, p->audio_rate,
                                0, NULL) < 0 || swr_init(p->resampler) < 0)
            return SEDGE_DECODE_FAILED;
    }
    int result = write_pcm(p, pcm, capacity, (const uint8_t **)f->extended_data,
                           f->nb_samples, start, count);
    av_frame_unref(f);
    return result;
}
/* One bounded decode pass to exact native audio duration; unlike playback
 * preview, never reset the deadline between calls. Device-independent. */
int sedge_m4a_next(Video *p, int16_t *samples, size_t capacity,
                    uint64_t *start, uint32_t *count) {
    if (!p || p->video_index != -1 || p->audio_index != 0 || !samples ||
        capacity != PCM_LIMIT || !start || !count) return SEDGE_DECODE_FAILED;
    *count = 0;
    for (;;) {
        if (expired(&p->input) || p->input.denied_opens || p->input.read_failed)
            return SEDGE_DECODE_FAILED;
        if (p->receiving) {
            int r = avcodec_receive_frame(p->audio, p->frame);
            if (r >= 0) {
                if (p->audio->profile != AV_PROFILE_AAC_LOW) return SEDGE_UNSUPPORTED_STREAM;
                int item = convert_audio(p, samples, capacity, start, count);
                if (item == 3) continue;
                return item;
            }
            if (r == AVERROR_EOF && p->demux_eof) {
                p->receiving = 0; p->audio_drained = 1; continue;
            }
            if (r != AVERROR(EAGAIN) || p->demux_eof) return SEDGE_DECODE_FAILED;
            p->receiving = 0;
        }
        if (p->demux_eof) {
            if (!p->audio_drained) {
                if (avcodec_send_packet(p->audio, NULL) < 0) return SEDGE_DECODE_FAILED;
                p->receiving = 1; continue;
            }
            if (!p->swr_drained) {
                if (!p->resampler) return SEDGE_DECODE_FAILED;
                int item = write_pcm(p, samples, capacity, NULL, 0, start, count);
                if (item == 2 || item < 0) return item;
                p->swr_drained = 1;
            }
            const AVStream *st = p->format->streams[0];
            if (p->audio_next_out != p->audio_total || p->audio_next_input <= 0 ||
                (st->nb_frames > 0 && (uint64_t)st->nb_frames != p->packets))
                return SEDGE_DECODE_FAILED;
            return 0;
        }
        int r = av_read_frame(p->format, p->packet);
        if (r == AVERROR_EOF) { p->demux_eof = 1; continue; }
        if (r < 0 || ++p->packets > PACKET_LIMIT ||
            p->packet->stream_index != 0 || p->packet->size <= 0 ||
            p->packet->size > 1024 * 1024 || (p->packet->flags & AV_PKT_FLAG_CORRUPT) ||
            p->packet->pos < 0 || (uint64_t)p->packet->pos > p->input.len ||
            (uint64_t)p->packet->size > p->input.len - (uint64_t)p->packet->pos)
            return SEDGE_DECODE_FAILED;
        r = avcodec_send_packet(p->audio, p->packet);
        av_packet_unref(p->packet);
        if (r < 0) return SEDGE_DECODE_FAILED;
        p->receiving = 1;
    }
}

int sedge_video_next(Video *p, uint8_t *out, size_t len, uint64_t *pts,
                     int16_t *pcm, size_t capacity, uint64_t *audio_start,
                     uint32_t *audio_count) {
    if (!p || !out || !pts || !audio_start || !audio_count || set_deadline(&p->input))
        return SEDGE_DECODE_FAILED;
    *audio_count = 0;
    for (;;) {
        if (expired(&p->input) || p->input.denied_opens) return SEDGE_DECODE_FAILED;
        if (p->receiving) {
            AVCodecContext *decoder = p->receiving == 1 ? p->decoder : p->audio;
            int r = avcodec_receive_frame(decoder, p->frame);
            if (r >= 0) {
                int item = p->receiving == 1 ? convert_frame(p, out, len, pts) :
                    convert_audio(p, pcm, capacity, audio_start, audio_count);
                if (item == 3) continue;
                return item;
            }
            if (r == AVERROR_EOF && p->demux_eof) {
                if (p->receiving == 1) p->video_drained = 1;
                else p->audio_drained = 1;
                p->receiving = 0;
                continue;
            }
            if (r != AVERROR(EAGAIN) || p->demux_eof) return SEDGE_DECODE_FAILED;
            p->receiving = 0;
        }
        if (p->demux_eof) {
            if (!p->video_drained) {
                if (avcodec_send_packet(p->decoder, NULL) < 0) return SEDGE_DECODE_FAILED;
                p->receiving = 1;
                continue;
            }
            if (p->audio && !p->audio_drained) {
                if (avcodec_send_packet(p->audio, NULL) < 0) return SEDGE_DECODE_FAILED;
                p->receiving = 2;
                continue;
            }
            if (p->audio && !p->swr_drained) {
                if (!p->resampler) return SEDGE_DECODE_FAILED;
                int item = write_pcm(p, pcm, capacity, NULL, 0, audio_start, audio_count);
                if (item == 2 || item < 0) return item;
                p->swr_drained = 1;
            }
            if (p->audio && p->audio_next_out != p->audio_total) return SEDGE_DECODE_FAILED;
            return 0;
        }
        int r = av_read_frame(p->format, p->packet);
        if (r == AVERROR_EOF) {
            p->demux_eof = 1;
            continue;
        }
        if (r < 0) return SEDGE_DECODE_FAILED;
        if (++p->packets > PACKET_LIMIT || p->packet->size <= 0 ||
            p->packet->size > 1024 * 1024 || (p->packet->flags & AV_PKT_FLAG_CORRUPT))
            return SEDGE_RESOURCE_LIMIT;
        if (p->packet->stream_index == p->video_index) p->receiving = 1;
        else if (p->audio && p->packet->stream_index == p->audio_index) p->receiving = 2;
        else return SEDGE_UNSUPPORTED_STREAM;
        r = avcodec_send_packet(p->receiving == 1 ? p->decoder : p->audio, p->packet);
        av_packet_unref(p->packet);
        if (r < 0) return SEDGE_DECODE_FAILED;
    }
}

int sedge_video_seek(Video *p, uint64_t position) {
    if (!p || position >= (uint64_t)p->duration_us || set_deadline(&p->input))
        return SEDGE_SEEK_FAILED;
    // Seek before a video keyframe to give AAC and resampler sufficient preroll.
    // The Rust worker trims PCM to the user's exact requested sample origin.
    uint64_t seek_us = position;
    if (p->audio) seek_us = seek_us > 100000 ? seek_us - 100000 : 0;
    if (seek_us >= (uint64_t)p->video_duration_us) seek_us = p->video_duration_us - 1;
    int64_t ts = av_rescale_q((int64_t)seek_us, AV_TIME_BASE_Q, p->timebase);
    if (ts < 0 || p->start_pts > INT64_MAX - ts) return SEDGE_SEEK_FAILED;
    p->input.read_bytes = 0;
    if (av_seek_frame(p->format, p->video_index, p->start_pts + ts, AVSEEK_FLAG_BACKWARD) < 0 ||
        p->input.denied_opens)
        return SEDGE_SEEK_FAILED;
    avcodec_flush_buffers(p->decoder);
    if (p->audio) avcodec_flush_buffers(p->audio);
    swr_free(&p->resampler);
    av_packet_unref(p->packet);
    av_frame_unref(p->frame);
    p->frames = 0; p->packets = 0; p->last_pts = -1;
    p->audio_next_input = -1; p->audio_next_out = -1;
    p->receiving = 0; p->demux_eof = 0;
    p->video_drained = 0; p->audio_drained = 0; p->swr_drained = 0;
    return 0;
}

/* Offline tests verify the no-secondary-IO callback directly without a URL. */
int sedge_video_test_secondary_denied(Video *p) {
    AVIOContext *io = NULL;
    if (!p || p->input.denied_opens) return 0;
    int r = p->format->io_open(p->format, &io, NULL, 0, NULL);
    return r == AVERROR(EACCES) && !io && p->input.denied_opens == 1;
}
