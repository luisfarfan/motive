// Vertical clips: decode one local file, run one filter graph and write MP4.
// Runs only inside the `motive clip-worker` process, never beside libobs work.
// Uses the FFmpeg libraries that OBS 33.0.1 already ships; no other binary.
#include <libavcodec/avcodec.h>
#include <libavfilter/avfilter.h>
#include <libavfilter/buffersink.h>
#include <libavfilter/buffersrc.h>
#include <libavformat/avformat.h>
#include <libavutil/avstring.h>
#include <libavutil/imgutils.h>
#include <libavutil/opt.h>
#include <stdbool.h>
#include <string.h>

// Keep in step with `stage` in src/clips/worker.rs.
enum { CLIP_OK, CLIP_OPEN, CLIP_NO_VIDEO, CLIP_DECODER, CLIP_FILTER, CLIP_ENCODER, CLIP_WRITE, CLIP_NO_SPACE, CLIP_STOPPED };

struct motive_clip_source {
	int64_t duration_us;
	int32_t width, height;
	double fps;
	bool audio;
};
typedef bool (*motive_clip_progress)(void *data, int percent);

struct media {
	AVFormatContext *file;
	int64_t origin; // file timestamp shown as zero, in microseconds
	int video, audio;
	AVCodecContext *decode[2]; // 0 video, 1 audio
};

static void close_media(struct media *m)
{
	avcodec_free_context(&m->decode[0]);
	avcodec_free_context(&m->decode[1]);
	avformat_close_input(&m->file);
}
static int open_decoder(struct media *m, int slot, int index)
{
	AVStream *stream = m->file->streams[index];
	const AVCodec *codec = NULL;
	// The generic "av1" decoder needs hardware this Mac may not have.
	if (stream->codecpar->codec_id == AV_CODEC_ID_AV1)
		codec = avcodec_find_decoder_by_name("libaom-av1");
	if (!codec)
		codec = avcodec_find_decoder(stream->codecpar->codec_id);
	AVCodecContext *context = codec ? avcodec_alloc_context3(codec) : NULL;
	if (!context)
		return CLIP_DECODER;
	m->decode[slot] = context;
	if (avcodec_parameters_to_context(context, stream->codecpar) < 0)
		return CLIP_DECODER;
	context->pkt_timebase = stream->time_base;
	context->thread_count = 0;
	return avcodec_open2(context, codec, NULL) < 0 ? CLIP_DECODER : CLIP_OK;
}
static int open_media(struct media *m, const char *path)
{
	memset(m, 0, sizeof *m);
	m->video = m->audio = -1;
	// Local containers Motive writes; nothing may open a playlist or a URL.
	AVDictionary *options = NULL;
	av_dict_set(&options, "protocol_whitelist", "file", 0);
	av_dict_set(&options, "format_whitelist", "matroska,webm,mov,mp4,m4a,3gp,3g2,mj2", 0);
	char *url = av_asprintf("file:%s", path);
	int result = url ? avformat_open_input(&m->file, url, NULL, &options) : -1;
	av_free(url);
	av_dict_free(&options);
	if (result < 0 || avformat_find_stream_info(m->file, NULL) < 0)
		return CLIP_OPEN;
	m->video = av_find_best_stream(m->file, AVMEDIA_TYPE_VIDEO, -1, -1, NULL, 0);
	m->audio = av_find_best_stream(m->file, AVMEDIA_TYPE_AUDIO, -1, m->video, NULL, 0);
	if (m->video < 0)
		return CLIP_NO_VIDEO;
	for (unsigned i = 0; i < m->file->nb_streams; i++)
		if ((int)i != m->video && (int)i != m->audio)
			m->file->streams[i]->discard = AVDISCARD_ALL;
	m->origin = m->file->start_time == AV_NOPTS_VALUE ? 0 : m->file->start_time;
	return CLIP_OK;
}
int motive_clip_probe(const char *path, struct motive_clip_source *source)
{
	av_log_set_level(AV_LOG_ERROR);
	struct media m;
	int result = open_media(&m, path);
	if (result == CLIP_OK) {
		AVStream *video = m.file->streams[m.video];
		AVRational rate = av_guess_frame_rate(m.file, video, NULL);
		source->width = video->codecpar->width;
		source->height = video->codecpar->height;
		source->fps = rate.den ? av_q2d(rate) : 0;
		source->audio = m.audio >= 0;
		source->duration_us = m.file->duration == AV_NOPTS_VALUE ? 0 : m.file->duration;
	}
	close_media(&m);
	return result;
}

struct graph {
	AVFilterGraph *graph;
	AVFilterContext *in, *out;
};
static int open_graph(struct graph *g, struct media *m, int slot, const char *text)
{
	AVCodecContext *decode = m->decode[slot];
	bool video = slot == 0;
	g->graph = avfilter_graph_alloc();
	AVBufferSrcParameters *p = av_buffersrc_parameters_alloc();
	if (!g->graph || !p)
		goto fail;
	g->in = avfilter_graph_alloc_filter(g->graph, avfilter_get_by_name(video ? "buffer" : "abuffer"), "in");
	g->out = avfilter_graph_alloc_filter(g->graph, avfilter_get_by_name(video ? "buffersink" : "abuffersink"), "out");
	if (!g->in || !g->out)
		goto fail;
	p->time_base = AV_TIME_BASE_Q; // every frame enters in microseconds from the clip start
	if (video) {
		p->format = decode->pix_fmt;
		p->width = decode->width;
		p->height = decode->height;
		p->sample_aspect_ratio = (AVRational){1, 1};
		p->color_space = decode->colorspace;
		p->color_range = decode->color_range;
	} else {
		p->format = decode->sample_fmt;
		p->sample_rate = decode->sample_rate;
		if (av_channel_layout_copy(&p->ch_layout, &decode->ch_layout) < 0)
			goto fail;
	}
	int result = av_buffersrc_parameters_set(g->in, p);
	av_channel_layout_uninit(&p->ch_layout);
	av_freep(&p);
	if (result < 0 || avfilter_init_str(g->in, NULL) < 0 || avfilter_init_str(g->out, NULL) < 0)
		goto fail;
	AVFilterInOut *from = avfilter_inout_alloc(), *to = avfilter_inout_alloc();
	if (!from || !to)
		goto fail;
	from->name = av_strdup("in");
	from->filter_ctx = g->in;
	to->name = av_strdup("out");
	to->filter_ctx = g->out;
	result = avfilter_graph_parse_ptr(g->graph, text, &to, &from, NULL);
	avfilter_inout_free(&from);
	avfilter_inout_free(&to);
	if (result >= 0 && avfilter_graph_config(g->graph, NULL) >= 0)
		return CLIP_OK;
fail:
	av_free(p);
	return CLIP_FILTER;
}

struct output {
	AVFormatContext *file;
	AVCodecContext *encode[2];
	AVStream *stream[2];
	AVPacket *packet;
	int64_t length;
	int percent;
	motive_clip_progress progress;
	void *data;
};
static int write_failure(int code)
{
	return code == AVERROR(ENOSPC) ? CLIP_NO_SPACE : CLIP_WRITE;
}
static int open_encoder(struct output *o, struct media *m, struct graph *g, int slot, const char *name, int fps,
			int64_t bitrate)
{
	const AVCodec *codec = avcodec_find_encoder_by_name(name);
	AVCodecContext *e = o->encode[slot] = codec ? avcodec_alloc_context3(codec) : NULL;
	if (!e)
		return CLIP_ENCODER;
	AVDictionary *options = NULL;
	e->bit_rate = bitrate;
	e->time_base = av_buffersink_get_time_base(g->out);
	if (slot == 0) {
		e->width = av_buffersink_get_w(g->out);
		e->height = av_buffersink_get_h(g->out);
		e->pix_fmt = av_buffersink_get_format(g->out);
		e->sample_aspect_ratio = (AVRational){1, 1};
		e->framerate = (AVRational){fps, 1};
		e->gop_size = fps * 2;
		e->max_b_frames = 0;
		e->profile = AV_PROFILE_H264_HIGH;
		e->colorspace = av_buffersink_get_colorspace(g->out);
		e->color_range = av_buffersink_get_color_range(g->out);
		e->color_primaries = m->decode[0]->color_primaries;
		e->color_trc = m->decode[0]->color_trc;
		e->rc_max_rate = bitrate * 3 / 2;
		e->rc_buffer_size = bitrate * 2;
		if (!strcmp(name, "libx264"))
			av_dict_set(&options, "preset", "veryfast", 0);
		else
			av_dict_set(&options, "realtime", "0", 0);
	} else {
		e->sample_rate = av_buffersink_get_sample_rate(g->out);
		e->sample_fmt = av_buffersink_get_format(g->out);
		if (av_buffersink_get_ch_layout(g->out, &e->ch_layout) < 0)
			return CLIP_ENCODER;
	}
	e->flags |= AV_CODEC_FLAG_GLOBAL_HEADER; // MP4 keeps headers outside packets
	int result = avcodec_open2(e, codec, &options);
	av_dict_free(&options);
	if (result < 0) {
		avcodec_free_context(&o->encode[slot]);
		return CLIP_ENCODER;
	}
	if (slot == 1 && e->frame_size)
		av_buffersink_set_frame_size(g->out, e->frame_size);
	return CLIP_OK;
}
static int add_stream(struct output *o, int slot)
{
	AVStream *stream = o->stream[slot] = avformat_new_stream(o->file, NULL);
	if (!stream || avcodec_parameters_from_context(stream->codecpar, o->encode[slot]) < 0)
		return CLIP_WRITE;
	stream->codecpar->codec_tag = 0;
	stream->time_base = o->encode[slot]->time_base;
	if (slot == 0)
		stream->avg_frame_rate = o->encode[slot]->framerate;
	return CLIP_OK;
}
static int encode(struct output *o, int slot, AVFrame *frame)
{
	AVCodecContext *e = o->encode[slot];
	int code = avcodec_send_frame(e, frame);
	if (code < 0 && code != AVERROR_EOF)
		return CLIP_ENCODER;
	while ((code = avcodec_receive_packet(e, o->packet)) >= 0) {
		if (slot == 0) {
			int64_t at = av_rescale_q(o->packet->pts, e->time_base, AV_TIME_BASE_Q);
			int percent = (int)av_clip64(at * 100 / o->length, 0, 99);
			if (percent > o->percent) {
				o->percent = percent;
				if (!o->progress(o->data, percent)) {
					av_packet_unref(o->packet);
					return CLIP_STOPPED;
				}
			}
			if (!o->packet->duration)
				o->packet->duration = av_rescale_q(1, av_inv_q(e->framerate), e->time_base);
		}
		av_packet_rescale_ts(o->packet, e->time_base, o->stream[slot]->time_base);
		o->packet->stream_index = o->stream[slot]->index;
		if ((code = av_interleaved_write_frame(o->file, o->packet)) < 0)
			return write_failure(code);
	}
	return code == AVERROR(EAGAIN) || code == AVERROR_EOF ? CLIP_OK : CLIP_ENCODER;
}

// Receives filtered frames. A still keeps the first one and stops there.
struct sink {
	struct output *output;
	AVFrame *still;
	bool done;
};
static int drain(struct graph *g, struct sink *sink, int slot, AVFrame *frame)
{
	int code;
	while (!sink->done && (code = av_buffersink_get_frame(g->out, frame)) >= 0) {
		int result = CLIP_OK;
		if (sink->still) {
			av_frame_move_ref(sink->still, frame);
			sink->done = true;
		} else {
			frame->pict_type = AV_PICTURE_TYPE_NONE;
			result = encode(sink->output, slot, frame);
		}
		av_frame_unref(frame);
		if (result)
			return result;
	}
	return sink->done || code == AVERROR(EAGAIN) || code == AVERROR_EOF ? CLIP_OK : CLIP_FILTER;
}

// Feeds [start, end) of the file to the graphs, with the start at zero.
static int pump(struct media *m, struct graph g[2], struct sink *sink, int64_t start, int64_t end)
{
	int index[2] = {m->video, g[1].graph ? m->audio : -1};
	bool finished[2] = {false, index[1] < 0};
	int64_t fed = 0;
	int result = CLIP_OK;
	AVPacket *packet = av_packet_alloc();
	AVFrame *frame = av_frame_alloc(), *filtered = av_frame_alloc();
	if (!packet || !frame || !filtered) {
		result = CLIP_DECODER;
		goto done;
	}
	// Land on the keyframe before the start; without an index read from zero.
	if (start > 0 && avformat_seek_file(m->file, -1, INT64_MIN, m->origin + start, m->origin + start, 0) < 0)
		avformat_seek_file(m->file, -1, INT64_MIN, m->origin, m->origin, 0);
	bool eof = false;
	while (!sink->done && !(finished[0] && finished[1])) {
		int slot = -1;
		if (!eof) {
			// A truncated last packet ends the file; it is not a failure.
			if (av_read_frame(m->file, packet) < 0)
				eof = true;
			else
				slot = packet->stream_index == index[0] ? 0 : packet->stream_index == index[1] ? 1 : -1;
		}
		for (int s = 0; s < 2; s++) {
			if (finished[s] || (!eof && s != slot))
				continue;
			// Damaged packets are skipped; what decodes is still used.
			avcodec_send_packet(m->decode[s], eof ? NULL : packet);
			int code;
			while (!finished[s] && (code = avcodec_receive_frame(m->decode[s], frame)) >= 0) {
				int64_t pts = frame->best_effort_timestamp;
				if (pts == AV_NOPTS_VALUE) {
					av_frame_unref(frame);
					continue;
				}
				pts = av_rescale_q(pts, m->file->streams[index[s]]->time_base, AV_TIME_BASE_Q);
				frame->pts = pts - m->origin - start;
				frame->duration = 0;
				if (frame->pts >= end - start) {
					finished[s] = true;
				} else {
					fed += s == 0;
					if (s == 0)
						frame->sample_aspect_ratio = (AVRational){1, 1};
					if (av_buffersrc_add_frame(g[s].in, frame) < 0)
						result = CLIP_FILTER;
					else
						result = drain(&g[s], sink, s, filtered);
				}
				av_frame_unref(frame);
				if (result)
					goto done;
				if (sink->done)
					break;
			}
			if (eof)
				finished[s] = true;
			if (finished[s] && !sink->done) {
				// The last picture is held until the exact end of the clip.
				if (av_buffersrc_close(g[s].in, end - start, 0) < 0)
					result = CLIP_FILTER;
				else
					result = drain(&g[s], sink, s, filtered);
				if (!result && !sink->still)
					result = encode(sink->output, s, NULL);
				if (result)
					goto done;
			}
		}
		av_packet_unref(packet);
	}
	if (!fed)
		result = CLIP_DECODER;
done:
	av_packet_free(&packet);
	av_frame_free(&frame);
	av_frame_free(&filtered);
	return result;
}

int motive_clip_render(const char *input, const char *path, const char *video_graph, const char *encoder, int64_t start,
		       int64_t end, int fps, int64_t bitrate, motive_clip_progress progress, void *data)
{
	struct media m;
	struct graph g[2] = {{0}};
	struct output o = {.length = end - start, .percent = -1, .progress = progress, .data = data};
	struct sink sink = {.output = &o};
	int result = open_media(&m, input);
	if (!result)
		result = open_decoder(&m, 0, m.video);
	if (!result && m.audio >= 0)
		result = open_decoder(&m, 1, m.audio);
	if (!result)
		result = open_graph(&g[0], &m, 0, video_graph);
	if (!result && m.audio >= 0) {
		char text[256];
		snprintf(text, sizeof text,
			 "atrim=start=0:end=%.6f,aresample=48000:async=1000:first_pts=0,"
			 "aformat=sample_fmts=fltp:channel_layouts=stereo",
			 (end - start) / 1e6);
		result = open_graph(&g[1], &m, 1, text);
	}
	if (!result)
		result = open_encoder(&o, &m, &g[0], 0, encoder, fps, bitrate);
	if (!result && m.audio >= 0)
		result = open_encoder(&o, &m, &g[1], 1, "aac", 0, 192000);
	if (result)
		goto done;
	o.packet = av_packet_alloc();
	result = CLIP_WRITE;
	if (!o.packet || avformat_alloc_output_context2(&o.file, NULL, "mp4", path) < 0 || add_stream(&o, 0) ||
	    (m.audio >= 0 && add_stream(&o, 1)))
		goto done;
	int code = avio_open(&o.file->pb, path, AVIO_FLAG_WRITE);
	if (code < 0) {
		result = write_failure(code);
		goto done;
	}
	AVDictionary *options = NULL;
	av_dict_set(&options, "movflags", "+faststart", 0); // upload pages can read it at once
	code = avformat_write_header(o.file, &options);
	av_dict_free(&options);
	if (code < 0) {
		result = write_failure(code);
		goto done;
	}
	result = pump(&m, g, &sink, start, end);
	if (!result && (code = av_write_trailer(o.file)) < 0)
		result = write_failure(code);
	code = avio_closep(&o.file->pb);
	if (!result && code < 0)
		result = write_failure(code);
done:
	if (o.file) {
		avio_closep(&o.file->pb);
		avformat_free_context(o.file);
	}
	av_packet_free(&o.packet);
	for (int i = 0; i < 2; i++) {
		avcodec_free_context(&o.encode[i]);
		avfilter_graph_free(&g[i].graph);
	}
	close_media(&m);
	return result;
}

// One picture of the same graph, which must end in an RGBA size known here.
int motive_clip_still(const char *input, const char *video_graph, int64_t at, uint8_t *rgba, int width, int height)
{
	struct media m;
	struct graph g[2] = {{0}};
	struct sink sink = {.still = av_frame_alloc()};
	int result = sink.still ? open_media(&m, input) : CLIP_OPEN;
	if (!result)
		result = open_decoder(&m, 0, m.video);
	if (!result)
		result = open_graph(&g[0], &m, 0, video_graph);
	if (!result)
		result = pump(&m, g, &sink, at, at + 1000000);
	if (!result && (!sink.done || sink.still->width != width || sink.still->height != height ||
			sink.still->format != AV_PIX_FMT_RGBA))
		result = CLIP_FILTER;
	if (!result)
		av_image_copy_plane(rgba, width * 4, sink.still->data[0], sink.still->linesize[0], width * 4, height);
	av_frame_free(&sink.still);
	avfilter_graph_free(&g[0].graph);
	close_media(&m);
	return result;
}
