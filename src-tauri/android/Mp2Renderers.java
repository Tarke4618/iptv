package io.github.tarke4618.iptv;

import android.content.Context;
import android.os.Handler;
import androidx.media3.common.C;
import androidx.media3.common.Format;
import androidx.media3.common.MimeTypes;
import androidx.media3.common.util.UnstableApi;
import androidx.media3.common.util.Util;
import androidx.media3.decoder.CryptoConfig;
import androidx.media3.decoder.DecoderException;
import androidx.media3.decoder.DecoderInputBuffer;
import androidx.media3.decoder.SimpleDecoder;
import androidx.media3.decoder.SimpleDecoderOutputBuffer;
import androidx.media3.exoplayer.DefaultRenderersFactory;
import androidx.media3.exoplayer.Renderer;
import androidx.media3.exoplayer.audio.AudioRendererEventListener;
import androidx.media3.exoplayer.audio.AudioSink;
import androidx.media3.exoplayer.audio.DecoderAudioRenderer;
import androidx.media3.exoplayer.mediacodec.MediaCodecSelector;
import java.util.ArrayList;

/** Let the device handle supported codecs, then offer software MPEG Layer II. */
@UnstableApi
final class Mp2Renderers extends DefaultRenderersFactory {
    Mp2Renderers(Context context) {
        super(context);
    }

    @Override
    protected void buildAudioRenderers(Context context, int mode, MediaCodecSelector selector,
            boolean fallback, AudioSink sink, Handler handler, AudioRendererEventListener listener,
            ArrayList<Renderer> out) {
        super.buildAudioRenderers(context, mode, selector, fallback, sink, handler, listener, out);
        out.add(new DecoderAudioRenderer<Mp2Decoder>(handler, listener, sink) {
            @Override public String getName() { return "MP2 audio"; }

            @Override protected int supportsFormatInternal(Format format) {
                if (!MimeTypes.AUDIO_MPEG_L2.equals(format.sampleMimeType)) return C.FORMAT_UNSUPPORTED_TYPE;
                if (format.cryptoType != C.CRYPTO_TYPE_NONE) return C.FORMAT_UNSUPPORTED_DRM;
                if (format.channelCount < 1 || format.channelCount > 2 || format.sampleRate <= 0 ||
                        !sinkSupportsFormat(Mp2Decoder.outputFormat(format))) return C.FORMAT_UNSUPPORTED_SUBTYPE;
                return C.FORMAT_HANDLED;
            }

            @Override protected Mp2Decoder createDecoder(Format format, CryptoConfig crypto) {
                return new Mp2Decoder(format);
            }

            @Override protected Format getOutputFormat(Mp2Decoder decoder) { return decoder.pcmFormat; }
        });
    }
}

@UnstableApi
final class Mp2Decoder extends SimpleDecoder<DecoderInputBuffer, SimpleDecoderOutputBuffer, DecoderException> {
    final Format pcmFormat;
    private final short[] pcm;
    private int badFrames;

    Mp2Decoder(Format format) {
        super(new DecoderInputBuffer[12], new SimpleDecoderOutputBuffer[12]);
        pcmFormat = outputFormat(format);
        pcm = new short[1152 * format.channelCount];
        setInitialInputBufferSize(2048);
    }

    static Format outputFormat(Format format) {
        return Util.getPcmFormat(C.ENCODING_PCM_16BIT, format.channelCount, format.sampleRate);
    }

    @Override public String getName() { return "Symphonia MP2"; }

    @Override protected DecoderInputBuffer createInputBuffer() {
        return new DecoderInputBuffer(DecoderInputBuffer.BUFFER_REPLACEMENT_MODE_NORMAL);
    }

    @Override protected SimpleDecoderOutputBuffer createOutputBuffer() {
        return new SimpleDecoderOutputBuffer(this::releaseOutputBuffer);
    }

    @Override protected DecoderException createUnexpectedDecodeException(Throwable cause) {
        return new DecoderException("MP2 audio decoder failed", cause);
    }

    // Media3's MPEG audio reader delivers one frame per buffer. Keep its
    // original timestamp so the selected language stays aligned with video.
    @Override protected DecoderException decode(DecoderInputBuffer input,
            SimpleDecoderOutputBuffer output, boolean reset) {
        if (reset) badFrames = 0;
        if (input.data == null || input.data.remaining() > 2048) return new DecoderException("Invalid MP2 frame");
        byte[] frame = new byte[input.data.remaining()];
        input.data.get(frame);
        if (!decodeFrame(frame, reset, pcmFormat.sampleRate, pcm)) {
            output.shouldBeSkipped = true;
            return ++badFrames >= 8 ? new DecoderException("Unreadable MP2 audio") : null;
        }
        badFrames = 0;
        output.init(input.timeUs, pcm.length * 2).asShortBuffer().put(pcm);
        return null;
    }

    private native boolean decodeFrame(byte[] input, boolean reset, int rate, short[] output);
}
