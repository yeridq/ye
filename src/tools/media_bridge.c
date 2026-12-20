#include <stdint.h>
#include <stdio.h>
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/opt.h>
#include <libswscale/swscale.h>

typedef struct {
    AVCodecContext *encoder;
    AVPacket *packet;
    AVFormatContext *movie;
    AVStream *track;
    AVIOContext *image;
    int packets;
} Output;

static int push(Output *out, AVFrame *frame) {
    int result = avcodec_send_frame(out->encoder, frame);
    if (result < 0) return result;
    while ((result = avcodec_receive_packet(out->encoder, out->packet)) >= 0) {
        if (out->movie) {
            AVPacket *p = out->packet;
            p->stream_index = out->track->index;
            if (p->duration <= 0) p->duration = 1;
            av_packet_rescale_ts(p, out->encoder->time_base, out->track->time_base);
            result = av_interleaved_write_frame(out->movie, p);
        } else {
            avio_write(out->image, out->packet->data, out->packet->size);
            result = out->image->error;
        }
        av_packet_unref(out->packet);
        if (result < 0) return result;
        out->packets++;
    }
    return result == AVERROR(EAGAIN) || result == AVERROR_EOF ? 0 : result;
}

static int begin(Output *out, AVStream *stream, AVFrame *f, const char *path,
                 int quality, const char *preset, AVRational rate) {
    const AVCodec *codec = avcodec_find_encoder_by_name(preset ? "libx264" : "mjpeg");
    if (!codec) return -1;
    AVCodecContext *enc = out->encoder = avcodec_alloc_context3(codec);
    if (!enc) return -1;
    enc->width = f->width;
    enc->height = f->height;
    enc->pix_fmt = AV_PIX_FMT_YUV420P;
    enc->time_base = av_inv_q(rate);
    enc->framerate = rate;
    enc->sample_aspect_ratio = f->sample_aspect_ratio;
    if (!enc->sample_aspect_ratio.num) enc->sample_aspect_ratio = stream->sample_aspect_ratio;
    enc->field_order = AV_FIELD_PROGRESSIVE;
    enc->color_primaries = f->color_primaries;
    enc->color_trc = f->color_trc;
    enc->colorspace = f->colorspace;
    enc->chroma_sample_location = f->chroma_location;
    if (preset) {
        enc->flags |= AV_CODEC_FLAG_GLOBAL_HEADER | AV_CODEC_FLAG_FRAME_DURATION;
        enc->color_range = AVCOL_RANGE_MPEG;
        char crf[12];
        snprintf(crf, sizeof(crf), "%d", quality);
        if (av_opt_set(enc->priv_data, "preset", preset, 0) < 0 ||
            av_opt_set(enc->priv_data, "crf", crf, 0) < 0) return -1;
    } else {
        enc->flags |= AV_CODEC_FLAG_QSCALE;
        enc->global_quality = FF_QP2LAMBDA * quality;
        enc->color_range = AVCOL_RANGE_JPEG;
        enc->thread_count = 1;
    }
    if (avcodec_open2(enc, codec, NULL) < 0) return -1;
    if (!preset) return avio_open(&out->image, path, AVIO_FLAG_WRITE);
    if (avformat_alloc_output_context2(&out->movie, NULL, "mp4", path) < 0) return -1;
    AVStream *track = out->track = avformat_new_stream(out->movie, NULL);
    if (!track || avcodec_parameters_from_context(track->codecpar, enc) < 0) return -1;
    track->time_base = enc->time_base;
    track->avg_frame_rate = rate;
    track->sample_aspect_ratio = enc->sample_aspect_ratio;
    av_dict_copy(&track->metadata, stream->metadata, 0);
    av_dict_set(&track->metadata, "encoder", LIBAVCODEC_IDENT " libx264", 0);
    if (avio_open(&out->movie->pb, path, AVIO_FLAG_WRITE) < 0) return -1;
    return avformat_write_header(out->movie, NULL);
}

__declspec(dllexport) int ye_media_v1(const char *source, const char *target, int64_t start,
                                    int64_t duration, int quality, const char *preset) {
    int status = -1, count = 0, eof = 0;
    int old_log = av_log_get_level();
    av_log_set_level(AV_LOG_QUIET);
    AVFormatContext *input = NULL;
    AVCodecContext *dec = NULL;
    AVPacket *packet = av_packet_alloc();
    AVFrame *frame = av_frame_alloc(), *jpeg = av_frame_alloc();
    SwsContext *scale = NULL;
    Output out = {0};
    out.packet = av_packet_alloc();
    AVDictionary *opts = NULL;
    if (!packet || !frame || !jpeg || !out.packet) goto done;
    av_dict_set(&opts, "protocol_whitelist", "file", 0);
    if (avformat_open_input(&input, source, av_find_input_format("mov"), &opts) < 0) goto done;
    if (!input->nb_streams || input->nb_streams > 2) goto done;
    AVStream *s = input->streams[0];
    if (s->codecpar->codec_id != AV_CODEC_ID_H264 || s->start_time != 0 ||
        s->codecpar->width <= 0 || s->codecpar->width > 4096 ||
        s->codecpar->height <= 0 || s->codecpar->height > 4096 ||
        av_packet_side_data_get(s->codecpar->coded_side_data, s->codecpar->nb_coded_side_data, AV_PKT_DATA_DISPLAYMATRIX)) goto done;
    AVRational rate = s->avg_frame_rate;
    if (rate.num <= 0 || rate.den <= 0 || av_q2d(rate) > 120) goto done;
    int64_t seek = av_rescale_q(start, AV_TIME_BASE_Q, s->time_base);
    int64_t first = av_rescale_q_rnd(seek, s->time_base, av_inv_q(rate), AV_ROUND_UP);
    int64_t offset = av_rescale_q(av_rescale_q(first, av_inv_q(rate), s->time_base) - seek,
                                 s->time_base, av_inv_q(rate));
    int64_t last = preset ? first + av_rescale_q_rnd(duration, AV_TIME_BASE_Q, av_inv_q(rate), AV_ROUND_UP) - offset : first + 1;
    if (first < 0 || last <= first || last-first > 240 || last > s->nb_frames) goto done;
    const AVCodec *codec = avcodec_find_decoder(AV_CODEC_ID_H264);
    if (!codec || !(dec = avcodec_alloc_context3(codec)) ||
        avcodec_parameters_to_context(dec, s->codecpar) < 0) goto done;
    dec->pkt_timebase = s->time_base;
    dec->thread_count = 1;
    if (avcodec_open2(dec, codec, NULL) < 0) goto done;
    if (start && av_seek_frame(input, 0, seek, AVSEEK_FLAG_BACKWARD) < 0) goto done;
    while (!eof && count < last-first) {
        int ret = av_read_frame(input, packet);
        if (ret == AVERROR_EOF) eof = 1;
        else if (ret < 0) goto done;
        if (!eof && packet->stream_index != 0) {
            av_packet_unref(packet);
            continue;
        }
        ret = avcodec_send_packet(dec, eof ? NULL : packet);
        av_packet_unref(packet);
        if (ret < 0) goto done;
        while (count < last-first) {
            ret = avcodec_receive_frame(dec, frame);
            if (ret == AVERROR(EAGAIN) || ret == AVERROR_EOF) break;
            if (ret < 0 || frame->best_effort_timestamp == AV_NOPTS_VALUE) goto done;
            int64_t index = av_rescale_q(frame->best_effort_timestamp, s->time_base, av_inv_q(rate));
            if (index < first) continue;
            if (index != first + count || frame->format != AV_PIX_FMT_YUV420P ||
                frame->width != s->codecpar->width || frame->height != s->codecpar->height ||
                frame->flags & (AV_FRAME_FLAG_INTERLACED | AV_FRAME_FLAG_CORRUPT) ||
                frame->color_range == AVCOL_RANGE_JPEG) goto done;
            if (!count && begin(&out, s, frame, target, quality, preset, rate) < 0) goto done;
            AVFrame *send = frame;
            if (!preset) {
                scale = sws_alloc_context();
                if (!scale || av_frame_copy_props(jpeg, frame) < 0) goto done;
                jpeg->width = frame->width;
                jpeg->height = frame->height;
                jpeg->format = AV_PIX_FMT_YUV420P;
                jpeg->color_range = AVCOL_RANGE_JPEG;
                if (sws_scale_frame(scale, jpeg, frame) < 0) goto done;
                jpeg->quality = out.encoder->global_quality;
                send = jpeg;
            }
            send->pts = preset ? count + offset : count;
            send->duration = 1;
            send->time_base = out.encoder->time_base;
            send->pict_type = AV_PICTURE_TYPE_NONE;
            send->flags &= ~AV_FRAME_FLAG_KEY;
            if (push(&out, send) < 0) goto done;
            count++;
        }
    }
    if (!count || count != last-first || push(&out, NULL) < 0 || out.packets != count) goto done;
    if (out.movie && av_write_trailer(out.movie) < 0) goto done;
    status = 0;
done:
    if (out.movie) {
        if (out.movie->pb && avio_closep(&out.movie->pb) < 0) status = -1;
        avformat_free_context(out.movie);
    }
    if (out.image && avio_closep(&out.image) < 0) status = -1;
    av_dict_free(&opts);
    sws_free_context(&scale);
    av_frame_free(&jpeg);
    av_frame_free(&frame);
    av_packet_free(&packet);
    av_packet_free(&out.packet);
    avcodec_free_context(&out.encoder);
    avcodec_free_context(&dec);
    avformat_close_input(&input);
    av_log_set_level(old_log);
    return status;
}
