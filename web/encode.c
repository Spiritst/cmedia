/* Isolated, in-memory Web encoders built from this package's locked LAME and
 * Xiph dependencies. PCM has already been validated and remixed in Rust. */
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <lame.h>
#include <vorbis/vorbisenc.h>
#include <ogg/ogg.h>

enum { LIMIT=268435456 };
static unsigned char *result;
static size_t used,capacity;
static float *samples;
static size_t sample_count;

static int append(const void *data, size_t len) {
    if (len > LIMIT-used) return -1;
    if (used+len > capacity) {
        size_t n = capacity ? capacity : 16384;
        while (n < used+len) n *= 2;
        unsigned char *next = realloc(result,n);
        if (!next) return -1;
        result = next;
        capacity = n;
    }
    if (len) memcpy(result+used,data,len);
    used += len;
    return 0;
}

void clear(void) {
    free(result); result=NULL;
    free(samples); samples=NULL;
    sample_count=capacity=used=0;
}
float *reserve(size_t bytes) {
    clear();
    if (!bytes || bytes%4 || bytes > LIMIT) return NULL;
    sample_count=bytes/4;
    samples=malloc(bytes);
    return samples;
}
unsigned char *output(void) { return result; }

static int mp3(int rate, int channels, int kbps) {
    if (channels > 2) return -1;
    lame_t ctl=lame_init();
    if (!ctl) return -1;
    int status=-1;
    unsigned char block[16384];
    if (lame_set_num_channels(ctl,channels)<0 || lame_set_in_samplerate(ctl,rate)<0 ||
        lame_set_out_samplerate(ctl,rate)<0 || lame_set_brate(ctl,kbps)<0 ||
        lame_set_bWriteVbrTag(ctl,1)<0 || lame_init_params(ctl)<0) goto done;
    size_t frames=sample_count/channels;
    for (size_t at=0; at<frames; at+=4096) {
        int n=frames-at < 4096 ? (int)(frames-at) : 4096;
        float *src=samples+at*channels;
        int size=channels==1 ? lame_encode_buffer_ieee_float(ctl,src,src,n,block,sizeof block)
                             : lame_encode_buffer_interleaved_ieee_float(ctl,src,n,block,sizeof block);
        if (size<0 || append(block,size)) goto done;
    }
    int size=lame_encode_flush(ctl,block,sizeof block);
    if (size<0 || append(block,size)) goto done;
    size_t header=lame_get_lametag_frame(ctl,block,sizeof block);
    if (header>used || header>sizeof block) goto done;
    if (header) memcpy(result,block,header);
    status=0;
done:
    lame_close(ctl);
    return status;
}

static int pages(ogg_stream_state *stream,int flush) {
    ogg_page page;
    int rc;
    while ((rc=flush ? ogg_stream_flush(stream,&page) : ogg_stream_pageout(stream,&page))>0) {
        if (append(page.header,page.header_len) || append(page.body,page.body_len)) return -1;
    }
    return rc;
}

static int vorbis(int rate, int channels, int kbps) {
    vorbis_info info;
    vorbis_comment comment;
    vorbis_dsp_state dsp;
    vorbis_block block;
    ogg_stream_state stream;
    ogg_packet header, meta, code, packet;
    int status=-1;
    const unsigned char layout[8][8]={{0},{0,1},{0,2,1},{0,1,2,3},
        {0,2,1,3,4},{0,2,1,4,5,3},{0,2,1,5,6,4,3},{0,2,1,6,7,4,5,3}};
    vorbis_info_init(&info);
    if (vorbis_encode_init(&info,channels,rate,-1,kbps*1000,-1)) {
        vorbis_info_clear(&info);
        vorbis_info_init(&info);
        if (vorbis_encode_init_vbr(&info,channels,rate,0.6f)) goto end;
    }
    if (vorbis_analysis_init(&dsp,&info)) goto end;
    if (vorbis_block_init(&dsp,&block)) goto dsp_done;
    if (ogg_stream_init(&stream,1)) goto block_done;
    vorbis_comment_init(&comment);
    if (vorbis_analysis_headerout(&dsp,&comment,&header,&meta,&code) ||
        ogg_stream_packetin(&stream,&header) || ogg_stream_packetin(&stream,&meta) ||
        ogg_stream_packetin(&stream,&code) || pages(&stream,1)) goto finish;
    size_t frames=sample_count/channels;
    for (size_t at=0;;at+=4096) {
        int n=at>=frames ? 0 : (frames-at<4096 ? (int)(frames-at) : 4096);
        if (n) {
            float **planes=vorbis_analysis_buffer(&dsp,n);
            if (!planes) goto finish;
            for (int ch=0;ch<channels;ch++)
                for (int j=0;j<n;j++)
                    planes[ch][j]=samples[(at+j)*channels+layout[channels-1][ch]];
        }
        if (vorbis_analysis_wrote(&dsp,n)) goto finish;
        int rc;
        while ((rc=vorbis_analysis_blockout(&dsp,&block))==1) {
            if (vorbis_analysis(&block,NULL) || vorbis_bitrate_addblock(&block)) goto finish;
            int got;
            while ((got=vorbis_bitrate_flushpacket(&dsp,&packet))==1)
                if (ogg_stream_packetin(&stream,&packet) || pages(&stream,0)) goto finish;
            if (got<0) goto finish;
        }
        if (rc<0) goto finish;
        if (!n) break;
    }
    status=pages(&stream,1);
finish:
    vorbis_comment_clear(&comment);
    ogg_stream_clear(&stream);
block_done:
    vorbis_block_clear(&block);
dsp_done:
    vorbis_dsp_clear(&dsp);
end:
    vorbis_info_clear(&info);
    return status;
}

int encode(int mode,int rate,int channels,int kbps) {
    if (!samples || channels<1 || channels>8 || sample_count%channels ||
        rate<1000 || rate>768000 || kbps<8 || kbps>1024) return -1;
    int failed=mode==1 ? mp3(rate,channels,kbps) : vorbis(rate,channels,kbps);
    return failed ? -1 : (int)used;
}
