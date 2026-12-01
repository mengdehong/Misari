use std::{os::fd::BorrowedFd, path::PathBuf, sync::Arc, time::Instant};

use anyhow::{Context, Result, bail};
use smithay_client_toolkit::{
    delegate_dmabuf,
    dmabuf::{DmabufFeedback, DmabufFormat, DmabufHandler, DmabufState},
};
use wallpaper_media::direct::Frame;
use wayland_client::{Connection, QueueHandle, protocol::wl_buffer::WlBuffer};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1::{Flags, ZwpLinuxBufferParamsV1},
    zwp_linux_dmabuf_feedback_v1::ZwpLinuxDmabufFeedbackV1,
};

use crate::{domain::Fit, pixels::Size};

use super::State;

pub(super) struct Support {
    pub render_node: PathBuf,
    pub formats: Vec<(u32, u64)>,
}

pub(super) struct Buffer {
    pub buffer: WlBuffer,
    pub frame: Arc<Frame>,
}

impl Drop for Buffer {
    fn drop(&mut self) {
        self.buffer.destroy();
    }
}

enum Import {
    Pending(ZwpLinuxBufferParamsV1, u64, Arc<Frame>, Instant),
    Ready(u64, Buffer),
    Failed(u64),
}

#[derive(Default)]
pub(super) struct Output {
    table: Vec<DmabufFormat>,
    pub support: Option<Support>,
    import: Option<Import>,
    in_use: Vec<Buffer>,
}

impl Output {
    fn feedback(&mut self, feedback: DmabufFeedback) {
        if !feedback.format_table().is_empty() {
            self.table = feedback.format_table().to_vec();
        }
        let main_device = feedback.main_device();
        self.support = (|| {
            let device = device_path(main_device)?;
            let node = device
                .join("drm")
                .read_dir()
                .ok()?
                .filter_map(Result::ok)
                .map(|entry| entry.file_name())
                .find(|name| name.as_encoded_bytes().starts_with(b"renderD"))?;
            let render_node = PathBuf::from("/dev/dri").join(node);
            let mut formats = Vec::new();
            for tranche in feedback.tranches() {
                if tranche.device != main_device
                    && device_path(tranche.device).as_ref() != Some(&device)
                {
                    continue;
                }
                for index in &tranche.formats {
                    let Some(format) = self.table.get(usize::from(*index)) else {
                        continue;
                    };
                    let pair = (format.format, format.modifier);
                    if format.modifier != 0x00ff_ffff_ffff_ffff && !formats.contains(&pair) {
                        formats.push(pair);
                    }
                }
            }
            (render_node.exists() && !formats.is_empty()).then_some(Support {
                render_node,
                formats,
            })
        })();
    }

    pub fn can_prepare(&self) -> bool {
        // A compositor may still be reading the previous frame when it asks for the next.
        self.in_use.len() < 3 && !matches!(self.import, Some(Import::Pending(..)))
    }

    pub fn import_started(&self) -> Option<Instant> {
        match self.import {
            Some(Import::Pending(_, _, _, started)) => Some(started),
            _ => None,
        }
    }

    pub fn discard_completed(&mut self, active: impl FnOnce(u64) -> bool) {
        if let Some(Import::Ready(owner, _) | Import::Failed(owner)) = &self.import
            && !active(*owner)
        {
            self.import = None;
        }
    }

    pub fn prepare(
        &mut self,
        dmabuf: &DmabufState,
        qh: &QueueHandle<State>,
        owner: u64,
        frame: &Arc<Frame>,
    ) -> Result<Option<Buffer>> {
        if !self.can_prepare() {
            return Ok(None);
        }
        match self.import.take() {
            Some(Import::Ready(id, ready)) if id == owner => return Ok(Some(ready)),
            Some(Import::Failed(id)) if id == owner => bail!("compositor rejected video DMA-BUF"),
            _ => {}
        }
        anyhow::ensure!(
            self.support
                .as_ref()
                .is_some_and(|support| support.formats.contains(&(frame.fourcc, frame.modifier))),
            "video DMA-BUF format is no longer in Wayland feedback"
        );
        let size = Size::new(frame.size[0], frame.size[1])?;
        let params = dmabuf
            .create_params(qh)
            .context("creating video DMA-BUF parameters")?;
        for (index, plane) in frame.planes.iter().enumerate() {
            // SAFETY: Frame retains the GstBuffer whose GstMemory owns these descriptors.
            let fd = unsafe { BorrowedFd::borrow_raw(plane.fd) };
            params.add(fd, index as u32, plane.offset, plane.stride, frame.modifier);
        }
        let params = params.create(
            size.width as i32,
            size.height as i32,
            frame.fourcc,
            Flags::empty(),
        );
        self.import = Some(Import::Pending(
            params,
            owner,
            frame.clone(),
            Instant::now(),
        ));
        Ok(None)
    }

    pub fn submitted(&mut self, buffer: Buffer) {
        self.in_use.push(buffer);
    }

    fn import_done(&mut self, params: &ZwpLinuxBufferParamsV1, buffer: Option<WlBuffer>) {
        if let Some(Import::Pending(pending, ..)) = &self.import
            && pending == params
        {
            let Some(Import::Pending(_, owner, frame, _)) = self.import.take() else {
                unreachable!();
            };
            self.import = Some(match buffer {
                Some(buffer) => Import::Ready(owner, Buffer { buffer, frame }),
                None => Import::Failed(owner),
            });
        } else if let Some(buffer) = buffer {
            buffer.destroy();
        }
    }
}

pub(super) fn source_rect(frame: [u32; 2], output: (u32, u32), fit: Fit) -> [f64; 4] {
    let [width, height] = frame.map(|value| u64::from(value) * 256);
    let (out_width, out_height) = (u64::from(output.0), u64::from(output.1));
    let (mut crop_width, mut crop_height) = (width, height);
    if fit == Fit::Cover {
        if width * out_height > height * out_width {
            crop_width = (height * out_width / out_height).max(1);
        } else {
            crop_height = (width * out_height / out_width).max(1);
        }
    }
    [
        (width - crop_width) / 2,
        (height - crop_height) / 2,
        crop_width,
        crop_height,
    ]
    .map(|part| part as f64 / 256.0)
}

fn device_path(device: libc::dev_t) -> Option<PathBuf> {
    std::fs::canonicalize(format!(
        "/sys/dev/char/{}:{}/device",
        libc::major(device),
        libc::minor(device)
    ))
    .ok()
}

impl DmabufHandler for State {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf
    }

    fn dmabuf_feedback(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &ZwpLinuxDmabufFeedbackV1,
        feedback: DmabufFeedback,
    ) {
        if let Some(presenter) = &mut self.presenter {
            presenter.video_output.feedback(feedback);
        }
    }

    fn created(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        params: &ZwpLinuxBufferParamsV1,
        buffer: WlBuffer,
    ) {
        params.destroy();
        if let Some(presenter) = &mut self.presenter {
            presenter.video_output.import_done(params, Some(buffer));
        } else {
            buffer.destroy();
        }
    }

    fn failed(&mut self, _: &Connection, _: &QueueHandle<Self>, params: &ZwpLinuxBufferParamsV1) {
        params.destroy();
        if let Some(presenter) = &mut self.presenter {
            presenter.video_output.import_done(params, None);
        }
    }

    fn released(&mut self, _: &Connection, _: &QueueHandle<Self>, buffer: &WlBuffer) {
        if let Some(presenter) = &mut self.presenter {
            presenter
                .video_output
                .in_use
                .retain(|lease| &lease.buffer != buffer);
        }
    }
}

delegate_dmabuf!(State);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_crops_the_original_raster_about_its_center() {
        assert_eq!(
            source_rect([3840, 2160], (2880, 1440), Fit::Cover),
            [0.0, 120.0, 3840.0, 1920.0]
        );
        assert_eq!(
            source_rect([3840, 2160], (1920, 1440), Fit::Cover),
            [480.0, 0.0, 2880.0, 2160.0]
        );
        assert_eq!(
            source_rect([3840, 2160], (1920, 1440), Fit::Stretch),
            [0.0, 0.0, 3840.0, 2160.0]
        );
    }
}
