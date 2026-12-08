/* Decoding H265 someone streams through Go Live, with FFmpeg's HEVC decoder
 * from vendor/ffmpeg-src: libwebrtc's FFmpeg, which decode.c uses for H264,
 * has none. On Windows, tries D3D11VA then DXVA2 GPU hardware decoding with
 * automatic fallback to multi-threaded CPU decoding. The same interface as
 * decode.c: whole access units in, I420 planes out, valid until the next call
 * on the decoder. */
#include <limits.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "libavcodec/avcodec.h"
#include "libavutil/hwcontext.h"

/* The widest or tallest picture a stream may send, as in decode.c. */
enum { MAX_SIDE = 8192 };

struct yapfast_hevc {
  AVCodecContext *context;
  AVPacket *packet;
  AVFrame *frame;
  AVFrame *sw_frame;
  AVBufferRef *hw_device;
  enum AVPixelFormat hw_pix_fmt;
  int hw_active;
  int hw_decoded_once;
  unsigned threads;
  unsigned char *padded;
  size_t padded_size;
  unsigned char *y_plane;
  size_t y_capacity;
  unsigned char *u_plane;
  unsigned char *v_plane;
  size_t uv_capacity;
};

struct yapfast_picture {
  int width;
  int height;
  const unsigned char *y;
  const unsigned char *u;
  const unsigned char *v;
  int y_stride;
  int u_stride;
  int v_stride;
};

static enum AVPixelFormat select_hw_format(AVCodecContext *ctx,
                                           const enum AVPixelFormat *pix_fmts) {
  struct yapfast_hevc *decoder = ctx->opaque;
  if (decoder && decoder->hw_pix_fmt != AV_PIX_FMT_NONE) {
    for (const enum AVPixelFormat *p = pix_fmts; *p != AV_PIX_FMT_NONE; p++) {
      if (*p == decoder->hw_pix_fmt) {
        decoder->hw_active = 1;
        return *p;
      }
    }
    decoder->hw_active = 0;
  }
  for (const enum AVPixelFormat *p = pix_fmts; *p != AV_PIX_FMT_NONE; p++) {
    if (*p == AV_PIX_FMT_YUV420P || *p == AV_PIX_FMT_YUVJ420P) return *p;
  }
  return avcodec_default_get_format(ctx, pix_fmts);
}

static int open_context(struct yapfast_hevc *decoder, const AVCodec *hevc,
                        enum AVHWDeviceType hw_type, enum AVPixelFormat hw_fmt) {
  avcodec_free_context(&decoder->context);
  av_buffer_unref(&decoder->hw_device);
  decoder->hw_pix_fmt = AV_PIX_FMT_NONE;
  decoder->hw_active = 0;
  decoder->hw_decoded_once = 0;

  decoder->context = avcodec_alloc_context3(hevc);
  if (!decoder->context) return -1;
  decoder->context->max_pixels = (int64_t)MAX_SIDE * MAX_SIDE;
  /* Show each frame as soon as it's decoded. */
  decoder->context->flags |= AV_CODEC_FLAG_LOW_DELAY;

  if (hw_type != AV_HWDEVICE_TYPE_NONE) {
    if (av_hwdevice_ctx_create(&decoder->hw_device, hw_type, NULL, NULL, 0) < 0) {
      avcodec_free_context(&decoder->context);
      return -1;
    }
    decoder->hw_pix_fmt = hw_fmt;
    decoder->hw_active = 1;
    decoder->context->hw_device_ctx = av_buffer_ref(decoder->hw_device);
    if (!decoder->context->hw_device_ctx) {
      avcodec_free_context(&decoder->context);
      av_buffer_unref(&decoder->hw_device);
      decoder->hw_pix_fmt = AV_PIX_FMT_NONE;
      decoder->hw_active = 0;
      return -1;
    }
    decoder->context->opaque = decoder;
    decoder->context->get_format = select_hw_format;
    /* Hardware decoders manage surfaces on a single decode thread. */
    decoder->context->thread_count = 1;
  } else {
    decoder->context->thread_count = (int)decoder->threads;
  }

  if (avcodec_open2(decoder->context, hevc, NULL) < 0) {
    avcodec_free_context(&decoder->context);
    av_buffer_unref(&decoder->hw_device);
    decoder->hw_pix_fmt = AV_PIX_FMT_NONE;
    decoder->hw_active = 0;
    return -1;
  }
  return 0;
}

static int fallback_to_cpu(struct yapfast_hevc *decoder) {
  const AVCodec *hevc = avcodec_find_decoder(AV_CODEC_ID_HEVC);
  if (!hevc) return -1;
  return open_context(decoder, hevc, AV_HWDEVICE_TYPE_NONE, AV_PIX_FMT_NONE);
}

void yapfast_hevc_free(struct yapfast_hevc *decoder) {
  if (!decoder) return;
  avcodec_free_context(&decoder->context);
  av_buffer_unref(&decoder->hw_device);
  av_packet_free(&decoder->packet);
  av_frame_free(&decoder->frame);
  av_frame_free(&decoder->sw_frame);
  free(decoder->padded);
  free(decoder->y_plane);
  free(decoder->u_plane);
  free(decoder->v_plane);
  free(decoder);
}

struct yapfast_hevc *yapfast_hevc_new(unsigned threads) {
  struct yapfast_hevc *decoder = calloc(1, sizeof *decoder);
  if (!decoder) return NULL;
  decoder->hw_pix_fmt = AV_PIX_FMT_NONE;
  decoder->threads = threads ? threads : 1;
  av_log_set_level(AV_LOG_ERROR);
  const AVCodec *hevc = avcodec_find_decoder(AV_CODEC_ID_HEVC);
  decoder->packet = av_packet_alloc();
  decoder->frame = av_frame_alloc();
  decoder->sw_frame = av_frame_alloc();
  if (!hevc || !decoder->packet || !decoder->frame || !decoder->sw_frame) {
    yapfast_hevc_free(decoder);
    return NULL;
  }
#ifdef _WIN32
  if (open_context(decoder, hevc, AV_HWDEVICE_TYPE_D3D11VA, AV_PIX_FMT_D3D11) == 0) {
    return decoder;
  }
  if (open_context(decoder, hevc, AV_HWDEVICE_TYPE_DXVA2, AV_PIX_FMT_DXVA2_VLD) == 0) {
    return decoder;
  }
#endif
  if (open_context(decoder, hevc, AV_HWDEVICE_TYPE_NONE, AV_PIX_FMT_NONE) < 0) {
    yapfast_hevc_free(decoder);
    return NULL;
  }
  return decoder;
}

const char *yapfast_hevc_engine(const struct yapfast_hevc *decoder) {
  if (decoder && decoder->hw_active) {
    if (decoder->hw_pix_fmt == AV_PIX_FMT_D3D11) return "D3D11VA";
    if (decoder->hw_pix_fmt == AV_PIX_FMT_DXVA2_VLD) return "DXVA2";
  }
  return "FFmpeg";
}

static int ensure_uv_planes(struct yapfast_hevc *decoder, size_t needed) {
  if (decoder->uv_capacity >= needed) return 0;
  unsigned char *u = realloc(decoder->u_plane, needed);
  if (!u) return -1;
  decoder->u_plane = u;
  unsigned char *v = realloc(decoder->v_plane, needed);
  if (!v) return -1;
  decoder->v_plane = v;
  decoder->uv_capacity = needed;
  return 0;
}

static int ensure_y_plane(struct yapfast_hevc *decoder, size_t needed) {
  if (decoder->y_capacity >= needed) return 0;
  unsigned char *y = realloc(decoder->y_plane, needed);
  if (!y) return -1;
  decoder->y_plane = y;
  decoder->y_capacity = needed;
  return 0;
}

/* Decodes one frame. Returns 1 with a picture, 0 when the decoder has none
 * yet, or a negative number when the frame couldn't be decoded. */
int yapfast_hevc_decode(struct yapfast_hevc *decoder, const unsigned char *data, size_t size,
                        struct yapfast_picture *picture) {
  if (size > INT_MAX - AV_INPUT_BUFFER_PADDING_SIZE) return -1;
  /* FFmpeg's bitstream readers may read a little past the end. */
  size_t needed = size + AV_INPUT_BUFFER_PADDING_SIZE;
  if (decoder->padded_size < needed) {
    unsigned char *grown = realloc(decoder->padded, needed);
    if (!grown) return -3;
    decoder->padded = grown;
    decoder->padded_size = needed;
  }
  memcpy(decoder->padded, data, size);
  memset(decoder->padded + size, 0, AV_INPUT_BUFFER_PADDING_SIZE);
  decoder->packet->data = decoder->padded;
  decoder->packet->size = (int)size;

  int ret = avcodec_send_packet(decoder->context, decoder->packet);
  if (ret < 0 && ret != AVERROR_INVALIDDATA && decoder->hw_pix_fmt != AV_PIX_FMT_NONE &&
      !decoder->hw_decoded_once) {
    if (fallback_to_cpu(decoder) == 0) {
      ret = avcodec_send_packet(decoder->context, decoder->packet);
    }
  }
  if (ret < 0) return -1;

  av_frame_unref(decoder->frame);
  int received = avcodec_receive_frame(decoder->context, decoder->frame);
  if (received == AVERROR(EAGAIN)) return 0;
  if (received < 0) {
    if (received != AVERROR_INVALIDDATA && decoder->hw_pix_fmt != AV_PIX_FMT_NONE &&
        !decoder->hw_decoded_once && fallback_to_cpu(decoder) == 0) {
      if (avcodec_send_packet(decoder->context, decoder->packet) < 0) return -1;
      av_frame_unref(decoder->frame);
      received = avcodec_receive_frame(decoder->context, decoder->frame);
      if (received == AVERROR(EAGAIN)) return 0;
      if (received < 0) return -1;
    } else {
      return -1;
    }
  }

  AVFrame *frame = decoder->frame;
  if (frame->format == AV_PIX_FMT_D3D11 || frame->format == AV_PIX_FMT_DXVA2_VLD) {
    av_frame_unref(decoder->sw_frame);
    if (av_hwframe_transfer_data(decoder->sw_frame, frame, 0) < 0) {
      if (fallback_to_cpu(decoder) == 0 &&
          avcodec_send_packet(decoder->context, decoder->packet) == 0) {
        av_frame_unref(decoder->frame);
        received = avcodec_receive_frame(decoder->context, decoder->frame);
        if (received == AVERROR(EAGAIN)) return 0;
        if (received < 0) return -1;
        frame = decoder->frame;
      } else {
        return -1;
      }
    } else {
      decoder->hw_decoded_once = 1;
      frame = decoder->sw_frame;
    }
  }

  if (frame->width <= 0 || frame->height <= 0 || frame->width > MAX_SIDE ||
      frame->height > MAX_SIDE) {
    return -2;
  }

  if (frame->format == AV_PIX_FMT_YUV420P || frame->format == AV_PIX_FMT_YUVJ420P) {
    picture->width = frame->width;
    picture->height = frame->height;
    picture->y = frame->data[0];
    picture->u = frame->data[1];
    picture->v = frame->data[2];
    picture->y_stride = frame->linesize[0];
    picture->u_stride = frame->linesize[1];
    picture->v_stride = frame->linesize[2];
    return 1;
  }

  if (frame->format == AV_PIX_FMT_NV12) {
    int cw = (frame->width + 1) / 2;
    int ch = (frame->height + 1) / 2;
    if (ensure_uv_planes(decoder, (size_t)cw * (size_t)ch) < 0) return -3;
    for (int row = 0; row < ch; row++) {
      const unsigned char *uv = frame->data[1] + (size_t)row * (size_t)frame->linesize[1];
      unsigned char *u_dst = decoder->u_plane + (size_t)row * (size_t)cw;
      unsigned char *v_dst = decoder->v_plane + (size_t)row * (size_t)cw;
      for (int col = 0; col < cw; col++) {
        u_dst[col] = uv[2 * col];
        v_dst[col] = uv[2 * col + 1];
      }
    }
    picture->width = frame->width;
    picture->height = frame->height;
    picture->y = frame->data[0];
    picture->u = decoder->u_plane;
    picture->v = decoder->v_plane;
    picture->y_stride = frame->linesize[0];
    picture->u_stride = cw;
    picture->v_stride = cw;
    return 1;
  }

  if (frame->format == AV_PIX_FMT_P010LE) {
    int w = frame->width;
    int h = frame->height;
    int cw = (w + 1) / 2;
    int ch = (h + 1) / 2;
    if (ensure_y_plane(decoder, (size_t)w * (size_t)h) < 0) return -3;
    if (ensure_uv_planes(decoder, (size_t)cw * (size_t)ch) < 0) return -3;
    for (int row = 0; row < h; row++) {
      const uint16_t *src = (const uint16_t *)(frame->data[0] + (size_t)row * (size_t)frame->linesize[0]);
      unsigned char *dst = decoder->y_plane + (size_t)row * (size_t)w;
      for (int col = 0; col < w; col++) {
        dst[col] = (unsigned char)(src[col] >> 8);
      }
    }
    for (int row = 0; row < ch; row++) {
      const uint16_t *src = (const uint16_t *)(frame->data[1] + (size_t)row * (size_t)frame->linesize[1]);
      unsigned char *u_dst = decoder->u_plane + (size_t)row * (size_t)cw;
      unsigned char *v_dst = decoder->v_plane + (size_t)row * (size_t)cw;
      for (int col = 0; col < cw; col++) {
        u_dst[col] = (unsigned char)(src[2 * col] >> 8);
        v_dst[col] = (unsigned char)(src[2 * col + 1] >> 8);
      }
    }
    picture->width = w;
    picture->height = h;
    picture->y = decoder->y_plane;
    picture->u = decoder->u_plane;
    picture->v = decoder->v_plane;
    picture->y_stride = w;
    picture->u_stride = cw;
    picture->v_stride = cw;
    return 1;
  }

  return -2;
}
