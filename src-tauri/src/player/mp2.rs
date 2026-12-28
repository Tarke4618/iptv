//! MPEG Layer II is common in dubbed TV feeds but optional on Android.
//! Media3's SimpleDecoder owns a dedicated thread for its entire lifetime.
//! Keep the synthesis filter there so no native pointers cross the JNI boundary.
use jni::JNIEnv;
use jni::objects::{JByteArray, JObject, JShortArray};
use jni::sys::{jboolean, jint};
use std::cell::RefCell;
use symphonia_bundle_mp3::MpaDecoder;
use symphonia_core::codecs::audio::{AudioCodecParameters, AudioDecoder, well_known::CODEC_ID_MP2};
use symphonia_core::packet::PacketRef;
use symphonia_core::units::{Duration, Timestamp};

thread_local! {
    static DECODER: RefCell<Option<MpaDecoder>> = const { RefCell::new(None) };
}

fn decode(frame: &[u8], reset: bool, rate: u32, pcm: &mut [i16]) -> bool {
    DECODER.with_borrow_mut(|slot| {
        if reset || slot.is_none() {
            let mut params = AudioCodecParameters::new();
            *slot = MpaDecoder::try_new(params.for_codec(CODEC_ID_MP2), &Default::default()).ok();
        }
        let Some(decoder) = slot else {
            return false;
        };
        let packet = PacketRef::new(0, Timestamp::ZERO, Duration::new(1152), frame);
        let Ok(samples) = decoder.decode_ref(&packet) else {
            return false;
        };
        if samples.spec().rate() != rate || samples.samples_interleaved() != pcm.len() {
            return false;
        }
        samples.copy_to_slice_interleaved(pcm);
        true
    })
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tarke4618_iptv_Mp2Decoder_decodeFrame(
    env: JNIEnv,
    _this: JObject,
    input: JByteArray,
    reset: jboolean,
    rate: jint,
    output: JShortArray,
) -> jboolean {
    let mut pcm = [0i16; 2304];
    let Ok(len @ (1152 | 2304)) = env.get_array_length(&output) else {
        return 0;
    };
    let pcm = &mut pcm[..len as usize];
    let Ok(frame) = env.convert_byte_array(input) else {
        return 0;
    };
    (decode(&frame, reset != 0, rate as u32, pcm)
        && env.set_short_array_region(&output, 0, pcm).is_ok()) as jboolean
}

#[test]
fn layer_two_checks_frame_size_and_pcm_format() {
    // MPEG-1 Layer II, 192 kbit/s, 48 kHz stereo, no allocated subbands.
    let mut frame = [0u8; 576];
    frame[..4].copy_from_slice(&[0xff, 0xfd, 0xa4, 0x00]);
    let mut pcm = [1; 2304];
    assert!(decode(&frame, true, 48000, &mut pcm));
    assert!(pcm.iter().all(|&s| s == 0));
    assert!(!decode(&frame[..200], false, 48000, &mut pcm));
    assert!(!decode(&frame, false, 44100, &mut pcm));
    assert!(!decode(&frame, false, 48000, &mut pcm[..1152]));
    assert!(decode(&frame, true, 48000, &mut pcm));
}
