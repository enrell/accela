use anyhow::{Context, Result};
use util::ResultExt;
use windows::Win32::{
    Foundation::{HMODULE, POINT},
    Graphics::{
        Direct3D::{
            D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_1,
            D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
        },
        Direct3D11::{
            D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_DEBUG,
            D3D11_FEATURE_D3D10_X_HARDWARE_OPTIONS, D3D11_FEATURE_DATA_D3D10_X_HARDWARE_OPTIONS,
            D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
        },
        DirectComposition::{DCompositionCreateDevice, IDCompositionDevice},
        Dxgi::{
            CreateDXGIFactory2, DXGI_ADAPTER_DESC1, DXGI_ADAPTER_FLAG_SOFTWARE,
            DXGI_CREATE_FACTORY_DEBUG, DXGI_CREATE_FACTORY_FLAGS, DXGI_GPU_PREFERENCE,
            DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, DXGI_GPU_PREFERENCE_MINIMUM_POWER,
            DXGI_GPU_PREFERENCE_UNSPECIFIED, IDXGIAdapter1, IDXGIDevice, IDXGIFactory6,
        },
        Gdi::{HMONITOR, MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint},
    },
};
use windows::core::Interface;

pub(crate) fn try_to_recover_from_device_lost<T>(
    mut f: impl FnMut() -> Result<T>,
    on_success: impl FnOnce(T),
    on_error: impl FnOnce(),
) {
    let result = (0..5).find_map(|i| {
        if i > 0 {
            // Add a small delay before retrying
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        f().log_err()
    });

    if let Some(result) = result {
        on_success(result);
    } else {
        on_error();
    }
}

#[derive(Clone)]
pub(crate) struct DirectXDevices {
    pub(crate) adapter: IDXGIAdapter1,
    pub(crate) dxgi_factory: IDXGIFactory6,
    pub(crate) device: ID3D11Device,
    pub(crate) device_context: ID3D11DeviceContext,
}

impl DirectXDevices {
    pub(crate) fn new() -> Result<Self> {
        let debug_layer_available = check_debug_layer_available();
        let dxgi_factory =
            get_dxgi_factory(debug_layer_available).context("Creating DXGI factory")?;
        let adapter =
            get_adapter(&dxgi_factory, debug_layer_available).context("Getting DXGI adapter")?;
        let (device, device_context) = {
            let mut context: Option<ID3D11DeviceContext> = None;
            let mut feature_level = D3D_FEATURE_LEVEL::default();
            let device = get_device(
                &adapter,
                Some(&mut context),
                Some(&mut feature_level),
                debug_layer_available,
            )
            .context("Creating Direct3D device")?;
            match feature_level {
                D3D_FEATURE_LEVEL_11_1 => {
                    log::info!("Created device with Direct3D 11.1 feature level.")
                }
                D3D_FEATURE_LEVEL_11_0 => {
                    log::info!("Created device with Direct3D 11.0 feature level.")
                }
                D3D_FEATURE_LEVEL_10_1 => {
                    log::info!("Created device with Direct3D 10.1 feature level.")
                }
                _ => unreachable!(),
            }
            (device, context.unwrap())
        };

        Ok(Self {
            adapter,
            dxgi_factory,
            device,
            device_context,
        })
    }
}

#[inline]
fn check_debug_layer_available() -> bool {
    #[cfg(debug_assertions)]
    {
        use windows::Win32::Graphics::Dxgi::{DXGIGetDebugInterface1, IDXGIInfoQueue};

        unsafe { DXGIGetDebugInterface1::<IDXGIInfoQueue>(0) }
            .log_err()
            .is_some()
    }
    #[cfg(not(debug_assertions))]
    {
        false
    }
}

#[inline]
fn get_dxgi_factory(debug_layer_available: bool) -> Result<IDXGIFactory6> {
    let factory_flag = if debug_layer_available {
        DXGI_CREATE_FACTORY_DEBUG
    } else {
        #[cfg(debug_assertions)]
        log::warn!(
            "Failed to get DXGI debug interface. DirectX debugging features will be disabled."
        );
        DXGI_CREATE_FACTORY_FLAGS::default()
    };
    unsafe { Ok(CreateDXGIFactory2(factory_flag)?) }
}

/// accela patch: `ACCELA_GPU` = `display` (the default) | `integrated` | `discrete` | `any`.
///
/// `display` is the GPU the primary monitor is plugged into: with any other one, every frame is
/// copied between the two before it is shown. On most hybrid laptops that is the integrated GPU,
/// which is also what is tried next: drawing text doesn't need the big one, and waking it costs
/// watts and a second at startup.
fn follows_display(value: Option<&str>) -> bool {
    !matches!(value, Some("integrated" | "discrete" | "any"))
}

/// The order in which Windows lists the adapters.
fn gpu_preference(value: Option<&str>) -> DXGI_GPU_PREFERENCE {
    match value {
        Some("discrete") => DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
        Some("any") => DXGI_GPU_PREFERENCE_UNSPECIFIED,
        Some("display" | "integrated") | None => DXGI_GPU_PREFERENCE_MINIMUM_POWER,
        Some(other) => {
            log::warn!("ACCELA_GPU={other}: expected display, integrated, discrete or any");
            DXGI_GPU_PREFERENCE_MINIMUM_POWER
        }
    }
}

/// Whether `monitor` is plugged into `adapter`.
fn drives(adapter: &IDXGIAdapter1, monitor: HMONITOR) -> bool {
    (0..)
        .map_while(|index| unsafe { adapter.EnumOutputs(index) }.ok())
        .filter_map(|output| unsafe { output.GetDesc() }.ok())
        .any(|desc| desc.AttachedToDesktop.as_bool() && desc.Monitor == monitor)
}

/// `items` with the ones that are `preferred` first, otherwise in the same order.
fn preferred_first<T>(items: Vec<T>, preferred: impl Fn(&T) -> bool) -> Vec<T> {
    let (mut first, rest): (Vec<T>, Vec<T>) = items.into_iter().partition(preferred);
    first.extend(rest);
    first
}

/// The first adapter that works in order of preference; software rendering only as a last resort.
fn get_adapter(dxgi_factory: &IDXGIFactory6, debug_layer_available: bool) -> Result<IDXGIAdapter1> {
    let choice = std::env::var("ACCELA_GPU").ok();
    let preference = gpu_preference(choice.as_deref());
    let mut adapters: Vec<IDXGIAdapter1> = (0..)
        .map_while(|index| unsafe {
            dxgi_factory
                .EnumAdapterByGpuPreference::<IDXGIAdapter1>(index, preference)
                .ok()
        })
        .chain((0..).map_while(|index| unsafe { dxgi_factory.EnumAdapters1(index).ok() }))
        .collect();
    if follows_display(choice.as_deref()) {
        let primary = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
        adapters = preferred_first(adapters, |adapter| drives(adapter, primary));
    }

    let mut software = None;
    for adapter in adapters {
        let desc = unsafe { adapter.GetDesc1() }.unwrap_or_default();
        let gpu_name = adapter_name(&desc);
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            software.get_or_insert(adapter);
            continue;
        }
        // Check to see whether the adapter supports Direct3D 11, but don't
        // create the actual device yet.
        match get_device(&adapter, None, None, debug_layer_available) {
            Ok(_) => {
                log::info!("Using GPU: {gpu_name}");
                return Ok(adapter);
            }
            Err(error) => log::warn!("Skipping GPU {gpu_name}: {error:#}"),
        }
    }

    log::warn!("No usable GPU, falling back to software rendering");
    let warp = match software {
        Some(adapter) => adapter,
        None => unsafe { dxgi_factory.EnumWarpAdapter() }.context("No DXGI adapter at all")?,
    };
    get_device(&warp, None, None, debug_layer_available).context("Software rendering")?;
    Ok(warp)
}

/// accela patch: whatever follows the terminator isn't part of the name (nor always zeros).
pub(crate) fn adapter_name(desc: &DXGI_ADAPTER_DESC1) -> String {
    let name = desc.Description.split(|&c| c == 0).next();
    String::from_utf16_lossy(name.unwrap_or_default())
        .trim()
        .to_string()
}

/// accela patch: Wine has the entry point but no implementation behind it.
pub(crate) fn direct_composition_available(devices: &DirectXDevices) -> bool {
    let device = devices.device.cast::<IDXGIDevice>().and_then(|device| {
        unsafe { DCompositionCreateDevice::<_, IDCompositionDevice>(&device) }.map(|_| ())
    });
    if let Err(error) = &device {
        log::warn!("DirectComposition is not available ({error}); windows will be opaque");
    }
    device.is_ok()
}

#[inline]
fn get_device(
    adapter: &IDXGIAdapter1,
    context: Option<*mut Option<ID3D11DeviceContext>>,
    feature_level: Option<*mut D3D_FEATURE_LEVEL>,
    debug_layer_available: bool,
) -> Result<ID3D11Device> {
    let mut device: Option<ID3D11Device> = None;
    let device_flags = if debug_layer_available {
        D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_DEBUG
    } else {
        D3D11_CREATE_DEVICE_BGRA_SUPPORT
    };
    unsafe {
        D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            device_flags,
            // 4x MSAA is required for Direct3D Feature Level 10.1 or better
            Some(&[
                D3D_FEATURE_LEVEL_11_1,
                D3D_FEATURE_LEVEL_11_0,
                D3D_FEATURE_LEVEL_10_1,
            ]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            feature_level,
            context,
        )?;
    }
    let device = device.unwrap();
    let mut data = D3D11_FEATURE_DATA_D3D10_X_HARDWARE_OPTIONS::default();
    unsafe {
        device
            .CheckFeatureSupport(
                D3D11_FEATURE_D3D10_X_HARDWARE_OPTIONS,
                &mut data as *mut _ as _,
                std::mem::size_of::<D3D11_FEATURE_DATA_D3D10_X_HARDWARE_OPTIONS>() as u32,
            )
            .context("Checking GPU device feature support")?;
    }
    if data
        .ComputeShaders_Plus_RawAndStructuredBuffers_Via_Shader_4_x
        .as_bool()
    {
        Ok(device)
    } else {
        Err(anyhow::anyhow!(
            "Required feature StructuredBuffer is not supported by GPU/driver"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_explicit_choice_ignores_the_display() {
        for value in [None, Some("display"), Some("nonsense")] {
            assert!(follows_display(value), "{value:?}");
        }
        for value in ["integrated", "discrete", "any"] {
            assert!(!follows_display(Some(value)), "{value}");
        }
    }

    #[test]
    fn the_adapter_of_the_display_goes_first_and_the_rest_keep_their_order() {
        let order =
            |display: &str| preferred_first(vec!["intel", "amd", "warp"], |a| *a == display);
        assert_eq!(order("amd"), ["amd", "intel", "warp"]);
        assert_eq!(order("intel"), ["intel", "amd", "warp"]);
        assert_eq!(order("none"), ["intel", "amd", "warp"]);
    }

    #[test]
    fn the_chosen_adapter_drives_the_primary_monitor() {
        // Only where some hardware adapter does: not on a server or over remote desktop.
        let factory = get_dxgi_factory(false).unwrap();
        let primary = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
        let hardware = |a: &IDXGIAdapter1| {
            let flags = unsafe { a.GetDesc1() }.unwrap().Flags;
            flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0
                && get_device(a, None, None, false).is_ok()
        };
        let any = (0..)
            .map_while(|index| unsafe { factory.EnumAdapters1(index) }.ok())
            .any(|a| hardware(&a) && drives(&a, primary));
        if any && follows_display(std::env::var("ACCELA_GPU").ok().as_deref()) {
            assert!(drives(&get_adapter(&factory, false).unwrap(), primary));
        }
    }

    #[test]
    fn gpu_preference_defaults_to_the_low_power_adapter() {
        assert_eq!(gpu_preference(None), DXGI_GPU_PREFERENCE_MINIMUM_POWER);
        assert_eq!(
            gpu_preference(Some("integrated")),
            DXGI_GPU_PREFERENCE_MINIMUM_POWER
        );
        assert_eq!(
            gpu_preference(Some("discrete")),
            DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE
        );
        assert_eq!(gpu_preference(Some("any")), DXGI_GPU_PREFERENCE_UNSPECIFIED);
        assert_eq!(
            gpu_preference(Some("nonsense")),
            DXGI_GPU_PREFERENCE_MINIMUM_POWER
        );
    }
}
