//! One USB/IP import on a private loopback connection. No export of physical USB devices.
use super::{Shared, usb};
use crate::audio::stream::MmcssTask;
use anyhow::{Result, ensure};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

// usbip-win2 v0.9.8.1 reports QueryBusTime as interrupt time in ms.
// A stream-relative counter makes usbaudio.sys backdate packets by uptime.
fn bus_frame() -> u32 {
    #[link(name = "api-ms-win-core-realtime-l1-1-1", kind = "raw-dylib")]
    unsafe extern "system" {
        fn QueryInterruptTimePrecise(time: *mut u64);
    }
    let mut time = 0;
    // SAFETY: this Windows 10+ API writes a single 64-bit time in 100 ns units.
    unsafe { QueryInterruptTimePrecise(&mut time) };
    (time / 10_000) as u32
}

const MAX_PACKETS: usize = 256;
const IMPORT: [u8; 8] = [1, 17, 128, 3, 0, 0, 0, 0];

fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap())
}
fn put(bytes: &mut [u8], offset: usize, n: u32) {
    bytes[offset..offset + 4].copy_from_slice(&n.to_be_bytes());
}

pub(super) fn import(socket: &mut TcpStream, bus: &str) -> Result<()> {
    let mut request = [0; 40];
    socket.read_exact(&mut request)?;
    ensure!(
        request[..8] == IMPORT && request[8..].split(|&b| b == 0).next() == Some(bus.as_bytes()),
        "Invalid USB/IP import"
    );
    let mut reply = [0; 320];
    reply[..4].copy_from_slice(&[1, 17, 0, 3]);
    reply[8..17].copy_from_slice(b"/sonvirel");
    reply[264..296].copy_from_slice(&request[8..]);
    put(&mut reply, 296, 1);
    put(&mut reply, 300, 1);
    put(&mut reply, 304, 2); // full speed
    reply[308..310].copy_from_slice(&usb::VID.to_be_bytes());
    reply[310..312].copy_from_slice(&usb::PID.to_be_bytes());
    reply[312..].copy_from_slice(&[1, 0, 0, 0, 0, 1, 1, 2]);
    socket.write_all(&reply)?;
    Ok(())
}

pub(super) fn serve(mut socket: TcpStream, shared: &Shared) -> Result<()> {
    let _task = MmcssTask::enable("Audio");
    let mut device = usb::Device::default();
    let mut next = Instant::now();
    let mut response = Vec::<u8>::with_capacity(48 + MAX_PACKETS * (usb::BYTES + 16));
    let mut descriptors = vec![0; MAX_PACKETS * 16];
    let mut scratch = [0; 4096];
    let mut frame = bus_frame();
    let trace = std::env::var_os("SONVIREL_USB_TRACE").is_some();
    let mut last_n = 0;
    loop {
        let mut header = [0; 48];
        socket.read_exact(&mut header)?;
        let command = word(&header, 0);
        let direction = word(&header, 12);
        let ep = word(&header, 16);
        ensure!(
            matches!(command, 1 | 2) && direction <= 1,
            "Invalid USB/IP command"
        );
        response.clear();
        response.resize(48, 0);
        put(&mut response, 0, command + 2);
        put(&mut response, 4, word(&header, 4));
        if command == 2 {
            // Ordered processing: the earlier transfer has already completed.
            socket.write_all(&response)?;
            continue;
        }
        let length = word(&header, 24) as usize;
        let n = word(&header, 32) as usize;
        if ep == 0 {
            ensure!(
                n == 0 || n == u32::MAX as usize,
                "ISO count on control endpoint"
            );
            let out = if direction == 0 {
                ensure!(length <= scratch.len(), "Control payload too long");
                socket.read_exact(&mut scratch[..length])?;
                &scratch[..length]
            } else {
                &[][..]
            };
            let old = device.streaming;
            let data = device.control(&header[40..], out);
            if trace {
                eprintln!(
                    "USB setup {:02x?} -> {:?}",
                    &header[40..],
                    data.as_ref().map(Vec::len)
                );
            }
            if old != device.streaming {
                shared.lock().unwrap().set_running(device.streaming);
                next = Instant::now();
                frame = bus_frame();
            }
            if let Some(mut data) = data {
                data.truncate(length);
                let actual = if direction == 0 {
                    out.len()
                } else {
                    data.len()
                };
                put(&mut response, 24, actual as u32);
                if direction == 1 {
                    response.extend_from_slice(&data);
                }
            } else {
                put(&mut response, 20, (-32i32) as u32); // EPIPE (STALL)
            }
        } else {
            ensure!(
                ep == 1 && direction == 1 && (1..=MAX_PACKETS).contains(&n),
                "Unexpected USB endpoint or ISO count {ep}/{n}"
            );
            if trace && n != last_n {
                eprintln!("USB IN {n} packets, {length} bytes");
                last_n = n;
            }
            let desc = &mut descriptors[..n * 16];
            socket.read_exact(desc)?;
            for d in desc.chunks_exact_mut(16) {
                let offset = word(d, 0) as usize;
                let capacity = word(d, 4) as usize;
                ensure!(
                    capacity >= usb::BYTES && offset + capacity <= length,
                    "Short USB capture packet {offset}/{capacity}/{length}"
                );
                put(d, 8, usb::BYTES as u32);
                put(d, 12, 0);
            }
            // Some host controllers handle SET_INTERFACE locally. An IN
            // request is itself proof that the active pipe is open.
            if !device.streaming {
                device.streaming = true;
                shared.lock().unwrap().set_running(true);
            }
            let now = Instant::now();
            if now.saturating_duration_since(next) > Duration::from_millis(10) {
                next = now;
                frame = bus_frame();
            }
            next += Duration::from_millis(n as u64);
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
            put(&mut response, 24, (n * usb::BYTES) as u32);
            put(&mut response, 28, frame);
            put(&mut response, 32, n as u32);
            frame = frame.wrapping_add(n as u32);
            response.resize(48 + n * usb::BYTES, 0);
            shared.lock().unwrap().read(&mut response[48..]);
            response.extend_from_slice(desc);
        }
        socket.write_all(&response)?;
    }
}
