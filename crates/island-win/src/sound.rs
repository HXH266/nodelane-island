//! 短提醒音。调用方在后台串行提交，播放结束或被打断即释放默认设备。
use crate::{Error, native::Apartment};
use island_core::activity::{AlertId, InterruptionLevel};
use std::{
    ffi::c_void,
    ops::Range,
    sync::mpsc::{self, SyncSender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::{
    Win32::Media::Audio::{AudioCategory_Alerts, WAVE_FORMAT_PCM, WAVEFORMATEX, XAudio2::*},
    core::{HRESULT, PCWSTR},
};

pub const MAX_BYTES: usize = 2 * 1024 * 1024;
const INVALID: Error = Error::Check("请选择 2 MiB、5 秒以内的 16 位 PCM WAV（单声道或双声道）");

pub struct Wave {
    bytes: Vec<u8>,
    samples: Range<usize>,
    format: WAVEFORMATEX,
    pub local_hash: Option<String>,
}

impl Wave {
    pub fn parse(bytes: Vec<u8>) -> Result<Self, Error> {
        if !(12..=MAX_BYTES).contains(&bytes.len())
            || &bytes[..4] != b"RIFF"
            || &bytes[8..12] != b"WAVE"
        {
            return Err(INVALID);
        }
        let word = |i| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
        let long = |i| u32::from(word(i)) | (u32::from(word(i + 2)) << 16);
        let end = 8 + long(4) as usize;
        if end > bytes.len() {
            return Err(INVALID);
        }
        let mut pos = 12;
        let mut format = None;
        let mut samples = None;
        // WAV 可夹带 LIST 等元数据，块长度不包含补齐偶数字节的填充。
        while pos + 8 <= end {
            let tag = &bytes[pos..pos + 4];
            let size = long(pos + 4) as usize;
            pos += 8;
            if pos + size > end {
                return Err(INVALID);
            }
            match tag {
                b"fmt " if size >= 16 => {
                    let channels = word(pos + 2);
                    let rate = long(pos + 4);
                    if word(pos) != WAVE_FORMAT_PCM as u16
                        || !matches!(channels, 1 | 2)
                        || !(XAUDIO2_MIN_SAMPLE_RATE..=XAUDIO2_MAX_SAMPLE_RATE).contains(&rate)
                        || word(pos + 14) != 16
                        || word(pos + 12) != channels * 2
                    {
                        return Err(INVALID);
                    }
                    format = Some(WAVEFORMATEX {
                        wFormatTag: WAVE_FORMAT_PCM as u16,
                        nChannels: channels,
                        nSamplesPerSec: rate,
                        nAvgBytesPerSec: rate * u32::from(channels) * 2,
                        nBlockAlign: channels * 2,
                        wBitsPerSample: 16,
                        cbSize: 0,
                    });
                }
                b"data" => samples = Some(pos..pos + size),
                _ => {}
            }
            pos += size + size % 2;
        }
        let format = format.ok_or(INVALID)?;
        let samples = samples.ok_or(INVALID)?;
        if samples.is_empty()
            || !samples.len().is_multiple_of(format.nBlockAlign as usize)
            || samples.len() > 5 * format.nAvgBytesPerSec as usize
        {
            return Err(INVALID);
        }
        Ok(Self {
            bytes,
            samples,
            format,
            local_hash: None,
        })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

#[derive(Default)]
pub struct Player {
    current: Option<Playback>,
    last_alert: Option<Instant>,
}

struct Playback {
    level: Option<InterruptionLevel>,
    loop_owner: Option<AlertId>,
    local_hash: Option<String>,
    stop: SyncSender<()>,
    thread: JoinHandle<()>,
}

impl Player {
    pub fn stop_local(&mut self, hash: &str) {
        // 移除副本时只停止实际使用它的播放，包括回退到本地默认音的循环。
        if self.current.as_ref().and_then(|p| p.local_hash.as_deref()) == Some(hash) {
            self.stop();
        }
    }

    pub fn stop_loop(&mut self, id: &AlertId) {
        // 多个胶囊可以同时显示提醒；失去播放权的旧提醒不能打断新声音或试听。
        if self.current.as_ref().and_then(|p| p.loop_owner.as_ref()) == Some(id) {
            self.stop();
        }
    }

    pub fn stop(&mut self) {
        if let Some(p) = self.current.take() {
            let _ = p.stop.try_send(());
            let _ = p.thread.join();
        }
    }

    pub fn play(
        &mut self,
        wave: Wave,
        volume: u8,
        level: Option<InterruptionLevel>,
        loop_owner: Option<AlertId>,
    ) -> Result<(), Error> {
        // 试听由用户主动触发。普通提醒不抢占、不排队；强提醒只打断普通提醒。
        if let Some(level) = level {
            let prominent = level == InterruptionLevel::Prominent;
            // 循环提前停止也保留普通提醒的最短间隔。
            if !prominent
                && self
                    .last_alert
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(1))
            {
                return Ok(());
            }
            if let Some(p) = &self.current
                && !p.thread.is_finished()
                && !(prominent
                    && matches!(
                        p.level,
                        Some(InterruptionLevel::Peek | InterruptionLevel::Banner)
                    ))
            {
                return Ok(());
            }
        }
        self.stop();
        let looping = loop_owner.is_some();
        let local_hash = wave.local_hash;
        let (stop, done) = mpsc::sync_channel(1);
        let signal = Signal(stop.clone());
        let (ready, result) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("Island alert sound".into())
            .spawn(move || {
                let play = || -> Result<(), Error> {
                    let _com = Apartment::init()?;
                    let callback = IXAudio2VoiceCallback::new(&signal);
                    let errors = IXAudio2EngineCallback::new(&signal);
                    let mut engine = None;
                    let mut master = None;
                    let mut source = None;
                    let data = &wave.bytes[wave.samples.clone()];
                    // SAFETY: 同线程独占引擎。PCM 和回调均活到引擎释放，错误返回也先释放引擎及其声音。
                    unsafe {
                        XAudio2CreateWithVersionInfo(
                            &mut engine,
                            0,
                            XAUDIO2_DEFAULT_PROCESSOR,
                            0x0a000000,
                        )?;
                        let engine = engine.ok_or(Error::Check("无法创建提醒音引擎"))?;
                        engine.RegisterForCallbacks(&*errors)?;
                        engine.CreateMasteringVoice(
                            &mut master,
                            0,
                            0,
                            0,
                            PCWSTR::null(),
                            None,
                            AudioCategory_Alerts,
                        )?;
                        engine.CreateSourceVoice(
                            &mut source,
                            &wave.format,
                            0,
                            1.,
                            &*callback,
                            None,
                            None,
                        )?;
                        let voice = source.ok_or(Error::Check("无法创建提醒音声源"))?;
                        voice.SetVolume(f32::from(volume.min(100)) / 100., 0)?;
                        voice.SubmitSourceBuffer(
                            &XAUDIO2_BUFFER {
                                Flags: XAUDIO2_END_OF_STREAM,
                                AudioBytes: data.len() as u32,
                                pAudioData: data.as_ptr(),
                                LoopCount: if looping { XAUDIO2_LOOP_INFINITE } else { 0 },
                                ..Default::default()
                            },
                            None,
                        )?;
                        voice.Start(0, 0)?;
                        let _ = ready.send(Ok(()));
                        // 循环由声源完成，只等撤回、抢占或设备错误；单次播放另留 1 秒提交余量。
                        if looping {
                            let _ = done.recv();
                        } else {
                            let _ = done.recv_timeout(Duration::from_secs(6));
                        }
                        voice.DestroyVoice();
                        if let Some(master) = master {
                            master.DestroyVoice();
                        }
                    }
                    Ok(())
                };
                if let Err(error) = play() {
                    let _ = ready.send(Err(error));
                }
            })?;
        result
            .recv()
            .map_err(|_| Error::Check("提醒音线程已退出"))??;
        if level.is_some() {
            self.last_alert = Some(Instant::now());
        }
        self.current = Some(Playback {
            level,
            loop_owner,
            local_hash,
            stop,
            thread,
        });
        Ok(())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

// XAudio2 回调线程仅发结束信号，不能在回调内销毁声源。
struct Signal(SyncSender<()>);
#[allow(non_snake_case)]
impl IXAudio2EngineCallback_Impl for Signal {
    fn OnCriticalError(&self, _: HRESULT) {
        self.OnStreamEnd();
    }
    fn OnProcessingPassStart(&self) {}
    fn OnProcessingPassEnd(&self) {}
}

#[allow(non_snake_case)]
impl IXAudio2VoiceCallback_Impl for Signal {
    fn OnStreamEnd(&self) {
        let _ = self.0.try_send(());
    }
    fn OnVoiceError(&self, _: *mut c_void, _: HRESULT) {
        self.OnStreamEnd();
    }
    fn OnVoiceProcessingPassStart(&self, _: u32) {}
    fn OnVoiceProcessingPassEnd(&self) {}
    fn OnBufferStart(&self, _: *mut c_void) {}
    fn OnBufferEnd(&self, _: *mut c_void) {}
    fn OnLoopEnd(&self, _: *mut c_void) {}
}
