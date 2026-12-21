use crate::{
    CameraCaptureItem, CameraDeviceInfo, CameraError, MIN_VALID_EPOCH_MS, is_radiometric_filename,
    sort_captures_newest_first,
};
use cb_core::flir::MAX_CAPTURE_BYTES;
use std::collections::VecDeque;
use windows::Win32::Devices::PortableDevices::{
    IPortableDevice, IPortableDeviceCapabilities, IPortableDeviceKeyCollection,
    IPortableDeviceManager, IPortableDeviceProperties, IPortableDeviceValues, PortableDeviceFTM,
    PortableDeviceKeyCollection, PortableDeviceManager, PortableDeviceValues,
    WPD_CATEGORY_STILL_IMAGE_CAPTURE, WPD_CLIENT_NAME, WPD_COMMAND_STILL_IMAGE_CAPTURE_INITIATE,
    WPD_CONTENT_TYPE_FOLDER, WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT, WPD_DEVICE_OBJECT_ID,
    WPD_OBJECT_CONTENT_TYPE, WPD_OBJECT_DATE_MODIFIED, WPD_OBJECT_NAME,
    WPD_OBJECT_ORIGINAL_FILE_NAME, WPD_OBJECT_SIZE, WPD_PROPERTY_COMMON_COMMAND_CATEGORY,
    WPD_PROPERTY_COMMON_COMMAND_ID, WPD_RESOURCE_DEFAULT,
};
use windows::Win32::Foundation::{PROPERTYKEY, RPC_E_CHANGED_MODE, S_FALSE, S_OK};
use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::Win32::System::Variant::{VT_DATE, VT_UI4, VT_UI8};
use windows_core::{GUID, HSTRING, PCWSTR, PWSTR};

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn init() -> Result<Self, CameraError> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == S_OK || hr == S_FALSE {
            Ok(Self {
                should_uninit: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self {
                should_uninit: false,
            })
        } else {
            Err(CameraError::Backend(format!(
                "COM initialization failed: {hr:?}"
            )))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

fn map_werr(ctx: &str, err: windows_core::Error) -> CameraError {
    CameraError::Backend(format!("{ctx}: {err}"))
}

unsafe fn pwstr_to_string_and_free(ptr: PWSTR) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let s = unsafe { ptr.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(ptr.0 as *const _)) };
    s
}

fn query_device_string(
    mgr: &IPortableDeviceManager,
    dev_id: PCWSTR,
    kind: DeviceStringKind,
) -> String {
    let mut len: u32 = 0;
    let res = unsafe {
        match kind {
            DeviceStringKind::FriendlyName => {
                mgr.GetDeviceFriendlyName(dev_id, PWSTR::null(), &mut len)
            }
            DeviceStringKind::Manufacturer => {
                mgr.GetDeviceManufacturer(dev_id, PWSTR::null(), &mut len)
            }
            DeviceStringKind::Description => {
                mgr.GetDeviceDescription(dev_id, PWSTR::null(), &mut len)
            }
        }
    };
    if res.is_err() || len == 0 {
        return String::new();
    }
    let mut buf = vec![0u16; len as usize];
    let pw = PWSTR(buf.as_mut_ptr());
    let res = unsafe {
        match kind {
            DeviceStringKind::FriendlyName => mgr.GetDeviceFriendlyName(dev_id, pw, &mut len),
            DeviceStringKind::Manufacturer => mgr.GetDeviceManufacturer(dev_id, pw, &mut len),
            DeviceStringKind::Description => mgr.GetDeviceDescription(dev_id, pw, &mut len),
        }
    };
    if res.is_err() {
        return String::new();
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

#[derive(Copy, Clone)]
enum DeviceStringKind {
    FriendlyName,
    Manufacturer,
    Description,
}

fn open_device(device_id: &str) -> Result<IPortableDevice, CameraError> {
    let client_info: IPortableDeviceValues =
        unsafe { CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| map_werr("create PortableDeviceValues", e))?;
    let name_h = HSTRING::from("cb-analyzer");
    unsafe { client_info.SetStringValue(&WPD_CLIENT_NAME, &name_h) }
        .map_err(|e| map_werr("set WPD client name", e))?;

    let device: IPortableDevice =
        unsafe { CoCreateInstance(&PortableDeviceFTM, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| map_werr("create PortableDeviceFTM", e))?;
    let dev_h = HSTRING::from(device_id);
    unsafe { device.Open(PCWSTR(dev_h.as_ptr()), &client_info) }.map_err(|e| {
        if e.code().0 as u32 == 0x8007_0002 || e.code().0 as u32 == 0x8007_0490 {
            CameraError::DeviceNotFound(device_id.to_string())
        } else {
            map_werr("open portable device", e)
        }
    })?;
    Ok(device)
}

fn check_supports_remote_capture(device: &IPortableDevice) -> bool {
    let Ok(caps): Result<IPortableDeviceCapabilities, _> = (unsafe { device.Capabilities() })
    else {
        return false;
    };
    let Ok(cmds) = (unsafe { caps.GetSupportedCommands() }) else {
        return false;
    };
    let mut count = 0u32;
    // Win32 metadata marks these out-params as `&`, but COM writes through the pointer.
    #[allow(clippy::unnecessary_mut_passed)]
    if unsafe { cmds.GetCount(&mut count) }.is_err() {
        return false;
    }
    for i in 0..count {
        let mut key = PROPERTYKEY::default();
        #[allow(clippy::unnecessary_mut_passed)]
        if unsafe { cmds.GetAt(i, &mut key) }.is_ok()
            && key == WPD_COMMAND_STILL_IMAGE_CAPTURE_INITIATE
        {
            return true;
        }
    }
    false
}

pub fn list_cameras() -> Result<Vec<CameraDeviceInfo>, CameraError> {
    let _com = ComGuard::init()?;
    let mgr: IPortableDeviceManager =
        unsafe { CoCreateInstance(&PortableDeviceManager, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| map_werr("create PortableDeviceManager", e))?;

    let mut count = 0u32;
    unsafe { mgr.GetDevices(std::ptr::null_mut(), &mut count) }
        .map_err(|e| map_werr("count WPD devices", e))?;
    if count == 0 {
        return Ok(Vec::new());
    }

    let mut raw_ids = vec![PWSTR::null(); count as usize];
    unsafe { mgr.GetDevices(raw_ids.as_mut_ptr(), &mut count) }
        .map_err(|e| map_werr("enumerate WPD devices", e))?;

    let mut out = Vec::new();
    for raw in raw_ids.into_iter().take(count as usize) {
        let device_id = unsafe { pwstr_to_string_and_free(raw) };
        if device_id.is_empty() {
            continue;
        }
        let dev_h = HSTRING::from(&device_id);
        let dev_pcw = PCWSTR(dev_h.as_ptr());
        let friendly_name = query_device_string(&mgr, dev_pcw, DeviceStringKind::FriendlyName);
        let manufacturer = query_device_string(&mgr, dev_pcw, DeviceStringKind::Manufacturer);
        let description = query_device_string(&mgr, dev_pcw, DeviceStringKind::Description);

        let is_flir = device_id.to_ascii_lowercase().contains("vid_09cb")
            || manufacturer.to_ascii_lowercase().contains("flir")
            || friendly_name.to_ascii_lowercase().contains("flir")
            || description.to_ascii_lowercase().contains("flir");

        let supports_remote_capture = if is_flir {
            match open_device(&device_id) {
                Ok(dev) => {
                    let ok = check_supports_remote_capture(&dev);
                    let _ = unsafe { dev.Close() };
                    ok
                }
                Err(_) => false,
            }
        } else {
            false
        };

        out.push(CameraDeviceInfo {
            device_id,
            friendly_name,
            manufacturer,
            description,
            is_flir,
            supports_remote_capture,
        });
    }

    out.sort_by(|a, b| {
        b.is_flir
            .cmp(&a.is_flir)
            .then_with(|| a.friendly_name.cmp(&b.friendly_name))
    });
    Ok(out)
}

fn ole_date_to_epoch_ms(ole_days: f64) -> Option<i64> {
    if !ole_days.is_finite() {
        return None;
    }
    // OLE Automation date 0.0 = 1899-12-30T00:00:00Z; Unix epoch 1970-01-01 = 25569.0 days.
    let unix_ms = ((ole_days - 25569.0) * 86_400_000.0).round() as i64;
    if unix_ms >= MIN_VALID_EPOCH_MS {
        Some(unix_ms)
    } else {
        None
    }
}

fn read_prop_string(vals: &IPortableDeviceValues, key: &PROPERTYKEY) -> Option<String> {
    let pw = unsafe { vals.GetStringValue(key) }.ok()?;
    let s = unsafe { pwstr_to_string_and_free(pw) };
    if s.is_empty() { None } else { Some(s) }
}

fn read_prop_u64(vals: &IPortableDeviceValues, key: &PROPERTYKEY) -> u64 {
    if let Ok(v) = unsafe { vals.GetUnsignedLargeIntegerValue(key) } {
        return v;
    }
    if let Ok(v) = unsafe { vals.GetUnsignedIntegerValue(key) } {
        return v as u64;
    }
    if let Ok(mut pv) = unsafe { vals.GetValue(key) } {
        let out = unsafe {
            let vt = pv.Anonymous.Anonymous.vt;
            if vt == VT_UI8 {
                pv.Anonymous.Anonymous.Anonymous.uhVal
            } else if vt == VT_UI4 {
                pv.Anonymous.Anonymous.Anonymous.ulVal as u64
            } else {
                0
            }
        };
        let _ = unsafe { PropVariantClear(&mut pv) };
        return out;
    }
    0
}

fn read_prop_date_ms(vals: &IPortableDeviceValues, key: &PROPERTYKEY) -> Option<i64> {
    let mut pv = unsafe { vals.GetValue(key) }.ok()?;
    let out = unsafe {
        let vt = pv.Anonymous.Anonymous.vt;
        if vt == VT_DATE {
            ole_date_to_epoch_ms(pv.Anonymous.Anonymous.Anonymous.date)
        } else {
            None
        }
    };
    let _ = unsafe { PropVariantClear(&mut pv) };
    out
}

fn build_capture_keys() -> Result<IPortableDeviceKeyCollection, CameraError> {
    let keys: IPortableDeviceKeyCollection =
        unsafe { CoCreateInstance(&PortableDeviceKeyCollection, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| map_werr("create PortableDeviceKeyCollection", e))?;
    unsafe {
        keys.Add(&WPD_OBJECT_NAME)
            .map_err(|e| map_werr("add WPD_OBJECT_NAME", e))?;
        keys.Add(&WPD_OBJECT_ORIGINAL_FILE_NAME)
            .map_err(|e| map_werr("add WPD_OBJECT_ORIGINAL_FILE_NAME", e))?;
        keys.Add(&WPD_OBJECT_CONTENT_TYPE)
            .map_err(|e| map_werr("add WPD_OBJECT_CONTENT_TYPE", e))?;
        keys.Add(&WPD_OBJECT_SIZE)
            .map_err(|e| map_werr("add WPD_OBJECT_SIZE", e))?;
        keys.Add(&WPD_OBJECT_DATE_MODIFIED)
            .map_err(|e| map_werr("add WPD_OBJECT_DATE_MODIFIED", e))?;
    }
    Ok(keys)
}

fn read_object_meta(
    props: &IPortableDeviceProperties,
    keys: &IPortableDeviceKeyCollection,
    object_id: &str,
) -> Option<(String, GUID, u64, Option<i64>)> {
    let obj_h = HSTRING::from(object_id);
    let vals = unsafe { props.GetValues(PCWSTR(obj_h.as_ptr()), keys) }.ok()?;
    let name = read_prop_string(&vals, &WPD_OBJECT_ORIGINAL_FILE_NAME)
        .or_else(|| read_prop_string(&vals, &WPD_OBJECT_NAME))
        .unwrap_or_default();
    let content_type = unsafe { vals.GetGuidValue(&WPD_OBJECT_CONTENT_TYPE) }.unwrap_or_default();
    let size = read_prop_u64(&vals, &WPD_OBJECT_SIZE);
    let modified_ms = read_prop_date_ms(&vals, &WPD_OBJECT_DATE_MODIFIED);
    Some((name, content_type, size, modified_ms))
}

pub fn list_captures(
    device_id: &str,
    limit: Option<usize>,
) -> Result<Vec<CameraCaptureItem>, CameraError> {
    let _com = ComGuard::init()?;
    let device = open_device(device_id)?;
    let res = (|| {
        let content = unsafe { device.Content() }.map_err(|e| map_werr("get WPD content", e))?;
        let props =
            unsafe { content.Properties() }.map_err(|e| map_werr("get WPD properties", e))?;
        let keys = build_capture_keys()?;

        const MAX_WPD_CONTAINERS: usize = 256;
        const MAX_WPD_OBJECTS_SCANNED: usize = 4096;

        let mut captures = Vec::new();
        let mut queue: VecDeque<(String, String, usize)> = VecDeque::new();
        let mut containers_visited = 0usize;
        let mut objects_scanned = 0usize;
        queue.push_back((
            unsafe { WPD_DEVICE_OBJECT_ID.to_string() }.unwrap_or_else(|_| "DEVICE".into()),
            String::new(),
            0,
        ));

        'traverse: while let Some((parent_id, folder_path, depth)) = queue.pop_front() {
            if depth >= 5 || containers_visited >= MAX_WPD_CONTAINERS {
                continue;
            }
            containers_visited += 1;
            let parent_h = HSTRING::from(&parent_id);
            let Ok(enum_ids) =
                (unsafe { content.EnumObjects(0, PCWSTR(parent_h.as_ptr()), None) })
            else {
                continue;
            };

            loop {
                let mut batch = [PWSTR::null(); 32];
                let mut fetched = 0u32;
                let hr = unsafe { enum_ids.Next(&mut batch, &mut fetched) };
                if hr.is_err() || fetched == 0 {
                    break;
                }
                for raw in batch.into_iter().take(fetched as usize) {
                    let obj_id = unsafe { pwstr_to_string_and_free(raw) };
                    if obj_id.is_empty() || objects_scanned >= MAX_WPD_OBJECTS_SCANNED {
                        continue;
                    }
                    objects_scanned += 1;
                    let Some((name, ctype, size, modified_ms)) =
                        read_object_meta(&props, &keys, &obj_id)
                    else {
                        continue;
                    };

                    let is_container = ctype == WPD_CONTENT_TYPE_FOLDER
                        || ctype == WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT;
                    if is_container {
                        if name.eq_ignore_ascii_case("doupdate") {
                            continue;
                        }
                        if containers_visited + queue.len() < MAX_WPD_CONTAINERS {
                            let next_path = if folder_path.is_empty() {
                                name
                            } else if name.is_empty() {
                                folder_path.clone()
                            } else {
                                format!("{folder_path}/{name}")
                            };
                            queue.push_back((obj_id, next_path, depth + 1));
                        }
                    } else if is_radiometric_filename(&name) && size > 0 {
                        captures.push(CameraCaptureItem {
                            object_id: obj_id,
                            file_name: name,
                            folder_path: folder_path.clone(),
                            size_bytes: size,
                            modified_epoch_ms: modified_ms,
                        });
                    }
                }
                if objects_scanned >= MAX_WPD_OBJECTS_SCANNED {
                    break 'traverse;
                }
                if hr == S_FALSE {
                    break;
                }
            }
        }

        sort_captures_newest_first(&mut captures);
        if let Some(max) = limit {
            captures.truncate(max);
        }
        Ok(captures)
    })();
    let _ = unsafe { device.Close() };
    res
}

pub fn read_capture_bytes(device_id: &str, object_id: &str) -> Result<Vec<u8>, CameraError> {
    let _com = ComGuard::init()?;
    let device = open_device(device_id)?;
    let res = (|| {
        let content = unsafe { device.Content() }.map_err(|e| map_werr("get WPD content", e))?;
        let resources =
            unsafe { content.Transfer() }.map_err(|e| map_werr("get WPD transfer", e))?;

        let obj_h = HSTRING::from(object_id);
        let mut optimal_buf_size = 0u32;
        let mut stream = None;
        unsafe {
            resources.GetStream(
                PCWSTR(obj_h.as_ptr()),
                &WPD_RESOURCE_DEFAULT,
                STGM_READ.0,
                &mut optimal_buf_size,
                &mut stream,
            )
        }
        .map_err(|e| map_werr("open WPD object stream", e))?;

        let stream = stream
            .ok_or_else(|| CameraError::Backend("WPD GetStream returned null stream".into()))?;
        let chunk_len = (optimal_buf_size as usize).clamp(16 * 1024, 256 * 1024);
        let mut chunk = vec![0u8; chunk_len];
        let mut out = Vec::new();

        loop {
            let mut read = 0u32;
            let hr = unsafe {
                stream.Read(
                    chunk.as_mut_ptr() as *mut _,
                    chunk_len as u32,
                    Some(&mut read),
                )
            };
            if hr.is_err() {
                return Err(CameraError::Backend(format!(
                    "WPD stream read failed: {hr:?}"
                )));
            }
            if read == 0 {
                break;
            }
            let next_len = out.len() + read as usize;
            if next_len as u64 > MAX_CAPTURE_BYTES {
                return Err(CameraError::InvalidRadiometric(
                    "capture file exceeds 64 MiB limit".into(),
                ));
            }
            out.extend_from_slice(&chunk[..read as usize]);
        }
        Ok(out)
    })();
    let _ = unsafe { device.Close() };
    res
}

pub fn trigger_remote_capture(device_id: &str) -> Result<(), CameraError> {
    let _com = ComGuard::init()?;
    let device = open_device(device_id)?;
    let res = (|| {
        if !check_supports_remote_capture(&device) {
            return Err(CameraError::RemoteCaptureUnsupported(
                "This camera does not expose a USB remote-shutter command (PTP InitiateCapture). Press the physical shutter button on the camera to capture and auto-import."
                    .into(),
            ));
        }

        let params: IPortableDeviceValues =
            unsafe { CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER) }
                .map_err(|e| map_werr("create PortableDeviceValues", e))?;
        unsafe {
            params
                .SetGuidValue(
                    &WPD_PROPERTY_COMMON_COMMAND_CATEGORY,
                    &WPD_CATEGORY_STILL_IMAGE_CAPTURE,
                )
                .map_err(|e| map_werr("set command category", e))?;
            params
                .SetUnsignedIntegerValue(
                    &WPD_PROPERTY_COMMON_COMMAND_ID,
                    WPD_COMMAND_STILL_IMAGE_CAPTURE_INITIATE.pid,
                )
                .map_err(|e| map_werr("set command id", e))?;
            device
                .SendCommand(0, &params)
                .map_err(|e| map_werr("send InitiateCapture", e))?;
        }
        Ok(())
    })();
    let _ = unsafe { device.Close() };
    res
}
