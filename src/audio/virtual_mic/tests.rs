use super::*;

#[test]
fn usbip_import_matches_the_enumerated_usb_device() -> Result<()> {
    use std::io::{Read, Write};

    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let mut client = TcpStream::connect(listener.local_addr()?)?;
    let (mut server, _) = listener.accept()?;
    server.set_read_timeout(Some(Duration::from_secs(2)))?;
    client.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut request = [0; 40];
    request[..8].copy_from_slice(&[1, 17, 128, 3, 0, 0, 0, 0]);
    request[8..11].copy_from_slice(b"1-1");
    client.write_all(&request)?;
    protocol::import(&mut server, "1-1")?;
    let mut reply = [0; 320];
    client.read_exact(&mut reply)?;

    let descriptor = usb::Device::default()
        .control(&[0x80, 6, 0, 1, 0, 0, 18, 0], &[])
        .unwrap();
    assert_eq!(&reply[308..312], &[0xff, 0xff, 0x53, 0x56]);
    assert_eq!(
        &reply[308..312],
        &[descriptor[9], descriptor[8], descriptor[11], descriptor[10]]
    );
    Ok(())
}

#[test]
fn pcm32_preserves_voice_range_and_saturates() {
    for x in [-1.0, -0.003, 0.0, 0.125, 0.875, 1.0] {
        assert_eq!(pcm32(x) as f32 / 2147483648.0, x);
    }
    assert_eq!(pcm32(f32::NAN), 0);
    assert_eq!(pcm32(1.2), i32::MAX);
    assert_eq!(pcm32(-1.2), i32::MIN);
}

#[test]
#[ignore = "requires usbip-win2 and exclusive test use of the virtual input"]
fn usb_microphone_delivers_pcm_then_silence() -> Result<()> {
    use crate::audio::{
        com::ComGuard,
        endpoint::{self, Flow},
        stream::{CaptureStream, StreamTuning},
        wave::{ChannelMode, Level},
    };
    use std::time::{Duration, Instant};

    let _com = ComGuard::init_mta()?;
    let mic = Connection::acquire()?;
    ensure!(
        claim_device().is_err(),
        "A second instance could claim the same USB device"
    );
    let device = endpoint::resolve(Flow::Capture, NAME)?;
    ensure!(is_microphone(&device.name));
    let mut reader = CaptureStream::open(&device.id, StreamTuning { period_ms: Some(2) })?;
    ensure!(reader.info.format.sample_rate == 48_000);
    eprintln!(
        "{} / {} / {:.2} ms",
        device.display(),
        reader.info.format.summary(),
        reader.info.period_ms()
    );
    let mut data = Vec::with_capacity(4096);
    let mut block = [0.0; BATCH];
    for (i, x) in block.iter_mut().enumerate() {
        *x = 0.05 * (std::f32::consts::TAU * i as f32 / 48.0).sin();
    }
    let start = Instant::now();
    let mut peak = 0.0f32;
    let mut tone_frames = 0;
    let mut input_count = 0;
    let mut gaps = 0;
    let mut flushed = false;
    let mut quiet = 0;
    while start.elapsed() < Duration::from_secs(2) {
        ensure!(reader.wait(500)?, "No USB audio packet");
        data.clear();
        reader.read_into(&mut data, ChannelMode::Mix, &mut Level::default())?;
        if data.is_empty() {
            continue;
        }
        if start.elapsed() < Duration::from_secs(1) {
            // Check the frequency as well as the level. Integer periods of
            // the 1 kHz reference fit exactly in a 480 sample capture block.
            for samples in data.chunks_exact(BATCH) {
                let (mut sin, mut cos, mut energy) = (0.0, 0.0, 0.0);
                for (i, &sample) in samples.iter().enumerate() {
                    let phase = std::f32::consts::TAU * i as f32 / 48.0;
                    sin += sample * phase.sin();
                    cos += sample * phase.cos();
                    energy += sample * sample;
                    peak = peak.max(sample.abs());
                }
                let tone = 2.0 * (sin * sin + cos * cos) / BATCH as f32;
                // A peak of 0.05 gives energy 0.6 in 480 samples. Reject
                // sustained attenuation even if the opening transient passes.
                if (0.54..=0.66).contains(&energy) && tone > 0.99 * energy {
                    tone_frames += BATCH;
                }
            }
            input_count += data.len();
            for chunk in data.chunks(BATCH) {
                // The test feeds from the receiver's 10 ms callback. Leave
                // two periods of slack for the receiver and USB schedules.
                let reply = mic.push(&block[..chunk.len()], 1440)?;
                gaps = reply.underruns;
                ensure!(reply.running == 1, "USB stream not running");
            }
        } else if !flushed {
            mic.flush()?;
            flushed = true;
        } else if start.elapsed() > Duration::from_millis(1300) {
            ensure!(
                data.iter().all(|v| v.abs() < 0.0001),
                "Stale audio after flush"
            );
            quiet += data.len();
        }
    }
    eprintln!(
        "1 kHz: sent peak 0.0500, received peak {peak:.4}, {tone_frames}/{input_count} clean samples, {quiet} silent samples, {gaps} underruns"
    );
    ensure!(
        (0.048..=0.052).contains(&peak)
            && tone_frames * 10 >= input_count * 8
            && input_count >= 38400
            && quiet >= 4800
            && gaps == 0,
        "Check the virtual input level (100%), audio enhancements, dropouts, and silence after flush"
    );
    drop(reader);
    drop(mic);
    let next = Connection::acquire()?;
    let reopened = endpoint::resolve(Flow::Capture, NAME)?;
    ensure!(
        device.id == reopened.id,
        "Endpoint ID changed after restart"
    );
    drop(next);
    let deadline = Instant::now() + PNP_TIMEOUT;
    while present()? {
        ensure!(
            Instant::now() < deadline,
            "Windows kept the virtual endpoint after shutdown"
        );
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

#[test]
fn no_reader_and_flush_never_replay_old_speech() {
    let mut q = Queue::new();
    let mut bytes = vec![255; usb::BYTES];
    assert_eq!(q.push(&[0.5; 480], 240).queued, 0);
    q.set_running(true);
    q.push(&[0.5; 480], 240);
    q.flush();
    q.read(&mut bytes);
    assert!(bytes.iter().all(|&b| b == 0));
    q.push(&[0.5; 480], 240);
    q.last_write -= Duration::from_secs(1);
    q.read(&mut bytes);
    assert!(bytes.iter().all(|&b| b == 0));
    q.push(&[0.5; 480], 240);
    q.set_running(false);
    q.set_running(true);
    q.read(&mut bytes);
    assert!(bytes.iter().all(|&b| b == 0));
}

#[test]
fn batched_read_preserves_order_and_inserts_only_leading_silence() {
    let mut q = Queue::new();
    q.set_running(true);
    let mut bytes = [0; usb::BYTES * 10];
    q.push(&[0.25; 240], 240);
    q.push(&[0.5; 240], 240);
    q.read(&mut bytes);
    let samples: Vec<_> = bytes
        .chunks_exact(4)
        .map(|p| i32::from_le_bytes(p.try_into().unwrap()))
        .collect();
    let first = samples.iter().position(|&s| s != 0).unwrap();
    assert!(first <= 240);
    assert!(
        samples[first..first + 240]
            .iter()
            .all(|&s| s == pcm32(0.25))
    );
    assert_eq!(q.pcm.len(), first);
    assert_eq!(q.status.underruns, 0);
    q.read(&mut bytes);
    assert_eq!(q.status.underruns, 1);
    assert!(bytes[first * 4..].iter().all(|&b| b == 0));
}

#[test]
fn overloaded_queue_is_bounded_and_recovers_with_fresh_samples() {
    let mut q = Queue::new();
    q.set_running(true);
    for _ in 0..(CAPACITY / BATCH) {
        q.push(&[0.25; BATCH], 240);
    }
    let report = q.push(&[0.5; BATCH], 240);
    assert_eq!(report.dropped as usize, CAPACITY / BATCH * BATCH);
    assert_eq!(q.pcm.len(), BATCH);
    assert!(q.pcm.iter().all(|&x| x == pcm32(0.5)));
}
