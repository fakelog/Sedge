/* Native Linux voice capture and memory-only mono Opus/Ogg encoding. ABI compiled
 * against actual ALSA, Opus and Ogg headers, never a guessed C structure layout. */
#include <alsa/asoundlib.h>
#include <opus/opus.h>
#include <ogg/ogg.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>

enum { RATE = 48000, FRAME = 960, MAX_FRAMES = RATE * 60, MAX_BYTES = 512 * 1024 };
void *sedge_capture_open(int null_test, int *error) {
    snd_pcm_t *device = NULL;
    /* Only the Rust native test path selects literal null. No arbitrary source. */
    int e = snd_pcm_open(&device, null_test ? "null" : "default", SND_PCM_STREAM_CAPTURE, SND_PCM_NONBLOCK);
    if (e >= 0) e = snd_pcm_set_params(device, SND_PCM_FORMAT_S16, SND_PCM_ACCESS_RW_INTERLEAVED, 1, RATE, 1, 100000);
    if (e >= 0) e = snd_pcm_nonblock(device, 1);
    if (e >= 0) e = snd_pcm_prepare(device);
    if (e >= 0) e = snd_pcm_start(device);
    if (e >= 0 && snd_pcm_state(device) != SND_PCM_STATE_RUNNING) e = -EIO;
    if (e < 0) { if (device) snd_pcm_close(device); *error = e; return NULL; }
    *error = 0;
    return device;
}
int sedge_capture_read(void *device, int16_t *samples, size_t count) {
    if (!device || !samples || count == 0 || count > FRAME) return -EINVAL;
    snd_pcm_sframes_t result = snd_pcm_readi(device, samples, count);
    if (result == -EAGAIN || result == -EINTR) return 0;
    if (result < 0) return (int) result;
    if ((size_t)result > count) return -EIO;
    return (int)result;
}
int sedge_capture_wait(void *device) {
    int result = snd_pcm_wait(device, 20); return result == -EINTR ? 0 : result;
}
void sedge_capture_close(void *device) {
    if (device) { snd_pcm_drop(device); snd_pcm_close(device); }
}
struct output { unsigned char *data; size_t used, size; };
static int append(struct output *o, const unsigned char *p, size_t n) {
    if (n > o->size - o->used) return -1;
    memcpy(o->data + o->used, p, n); o->used += n; return 0;
}
static int packet(ogg_stream_state *s, unsigned char *data, long len, int bos, int eos, ogg_int64_t pos, ogg_int64_t no) {
    ogg_packet p = {.packet=data,.bytes=len,.b_o_s=bos,.e_o_s=eos,.granulepos=pos,.packetno=no};
    return ogg_stream_packetin(s, &p);
}
static int flush(ogg_stream_state *s, struct output *o) {
    ogg_page page;
    while (ogg_stream_flush(s, &page) > 0) {
        if (append(o,page.header,(size_t)page.header_len) || append(o,page.body,(size_t)page.body_len)) return -1;
    }
    return 0;
}
static void le16(unsigned char *p, unsigned v) { p[0]=(unsigned char)v; p[1]=(unsigned char)(v>>8); }
static void le32(unsigned char *p, unsigned v) { for(unsigned i=0;i<4;i++)p[i]=(unsigned char)(v>>(8*i)); }
int sedge_voice_encode(const int16_t *pcm, size_t frames, unsigned serial, unsigned char *bytes, size_t limit, size_t *size) {
    if (!pcm || !bytes || !size || frames < FRAME || frames > MAX_FRAMES || !limit || limit > MAX_BYTES) return -1;
    *size = 0;
    struct output o = {.data=bytes,.size=limit};
    int error = 0, status = -1, initialized = 0;
    OpusEncoder *enc = opus_encoder_create(RATE, 1, OPUS_APPLICATION_VOIP, &error);
    if (!enc || error != OPUS_OK) goto done;
    if (opus_encoder_ctl(enc,OPUS_SET_BITRATE(24000)) != OPUS_OK || opus_encoder_ctl(enc,OPUS_SET_VBR(1)) != OPUS_OK) goto done;
    int skip = 0;
    if (opus_encoder_ctl(enc,OPUS_GET_LOOKAHEAD(&skip)) != OPUS_OK || skip <= 0 || skip >= FRAME) goto done;
    ogg_stream_state stream;
    if (ogg_stream_init(&stream,(int)serial)) goto done;
    initialized = 1;
    unsigned char head[19] = {0};
    memcpy(head,"OpusHead",8); head[8]=1;head[9]=1;le16(head+10,(unsigned)skip);le32(head+12,RATE);
    if (packet(&stream,head,sizeof(head),1,0,0,0)||flush(&stream,&o)) goto done;
    const char vendor[]="Sedge";
    unsigned char tags[16+sizeof(vendor)-1]={0};
    memcpy(tags,"OpusTags",8);le32(tags+8,sizeof(vendor)-1);memcpy(tags+12,vendor,sizeof(vendor)-1);
    if (packet(&stream,tags,sizeof(tags),0,0,0,1)||flush(&stream,&o)) goto done;
    const size_t need=frames+(size_t)skip, count=(need+FRAME-1)/FRAME;
    int16_t block[FRAME]; unsigned char encoded[4000];
    for(size_t p=0;p<count;p++) {
        memset(block,0,sizeof(block));size_t start=p*FRAME;
        size_t avail=start<frames?frames-start:0;if(avail>FRAME)avail=FRAME;
        if(avail)memcpy(block,pcm+start,avail*sizeof(*block));
        int n=opus_encode(enc,block,FRAME,encoded,sizeof(encoded));
        /* Erase the raw stack buffer even on error. */
        volatile int16_t *clear=block;for(size_t i=0;i<FRAME;i++)clear[i]=0;
        if(n<=0)goto done;
        int final=p+1==count;
        if(packet(&stream,encoded,n,0,final,(ogg_int64_t)(final?need:(p+1)*FRAME),(ogg_int64_t)p+2)||flush(&stream,&o))goto done;
    }
    *size=o.used;status=0;
done:
    if(initialized)ogg_stream_clear(&stream);
    if(enc)opus_encoder_destroy(enc);
    return status;
}
