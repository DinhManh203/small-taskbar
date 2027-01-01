//! Hiệu ứng kính mờ trong suốt Windows 11 (`HostBackdropBrush` + Direct2D Gaussian Blur GPU)
//! theo đúng kỹ thuật COM interop của Pilune, kèm hàm kiểm tra fallback an toàn.

use std::mem::size_of;
use std::sync::Mutex;

use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffect_Impl, IGraphicsEffectSource, IGraphicsEffectSource_Impl,
};
use windows::UI::Composition::{
    CompositionBackdropBrush, CompositionBrush, CompositionEffectSourceParameter, Compositor,
};
use windows::Win32::Foundation::{E_INVALIDARG, HWND};
use windows::Win32::Graphics::Direct2D::Common::D2D1_BORDER_MODE_HARD;
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1GaussianBlur, D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED,
    D2D1_GAUSSIANBLUR_PROP_BORDER_MODE, D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION,
    D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_HOSTBACKDROPBRUSH, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    GRAPHICS_EFFECT_PROPERTY_MAPPING, GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT,
    IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};
use windows::core::{AgileReference, BOOL, GUID, HSTRING, Interface, PCWSTR, h, implement, w};

fn windows_build() -> u32 {
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut OSVERSIONINFOW) -> i32;
    }
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` đúng kích thước và sống suốt lời gọi `RtlGetVersion`.
    if unsafe { RtlGetVersion(&mut info) } == 0 {
        info.dwBuildNumber
    } else {
        0
    }
}

/// Kiểm tra Windows hiện tại có bật được kính mờ `HostBackdropBrush` không.
pub fn is_supported() -> bool {
    if windows_build() < 22_000 {
        return false;
    }
    // SAFETY: `GetSystemMetrics(SM_REMOTESESSION)` không cần con trỏ và an toàn mọi lúc.
    if unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0 {
        return false;
    }
    let mut power = SYSTEM_POWER_STATUS::default();
    // SAFETY: `power` hợp lệ; `SystemStatusFlag == 1` là đang bật tiết kiệm pin.
    if unsafe { GetSystemPowerStatus(&mut power) }.is_ok() && power.SystemStatusFlag == 1 {
        return false;
    }
    let mut val = 1u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: Đọc `EnableTransparency` từ HKCU; không có khoá thì mặc định bật (1).
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut val).cast()),
            Some(&mut size),
        )
    };
    !(ok.is_ok() && val == 0)
}

/// Bật/tắt `DWMWA_USE_HOSTBACKDROPBRUSH` và `DwmExtendFrameIntoClientArea(-1)` cho cửa sổ popup.
pub fn set_window_backdrop(hwnd: HWND, on: bool) -> bool {
    let val = BOOL(i32::from(on));
    let margins = if on {
        MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        }
    } else {
        MARGINS::default()
    };
    // SAFETY: `hwnd` hợp lệ; `val` và `margins` sống suốt lời gọi DWM.
    unsafe {
        let ok = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_HOSTBACKDROPBRUSH,
            (&raw const val).cast(),
            size_of::<BOOL>() as u32,
        )
        .is_ok();
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        on && ok
    }
}

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct GaussianBlurEffect {
    name: Mutex<HSTRING>,
    blur_amount: f32,
    source: AgileReference<IGraphicsEffectSource>,
}

impl IGraphicsEffectSource_Impl for GaussianBlurEffect_Impl {}

impl IGraphicsEffect_Impl for GaussianBlurEffect_Impl {
    fn Name(&self) -> windows::core::Result<HSTRING> {
        Ok(self.name.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    fn SetName(&self, name: &HSTRING) -> windows::core::Result<()> {
        *self.name.lock().unwrap_or_else(|e| e.into_inner()) = name.clone();
        Ok(())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for GaussianBlurEffect_Impl {
    fn GetEffectId(&self) -> windows::core::Result<GUID> {
        Ok(CLSID_D2D1GaussianBlur)
    }

    fn GetNamedPropertyMapping(
        &self,
        name: &PCWSTR,
        index: *mut u32,
        mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> windows::core::Result<()> {
        if name.is_null() || index.is_null() || mapping.is_null() {
            return Err(E_INVALIDARG.into());
        }
        // SAFETY: `name` là chuỗi UTF-16 NUL-terminated do Composition truyền vào.
        let prop = unsafe { name.to_string() }.unwrap_or_default();
        let idx = match prop.as_str() {
            "BlurAmount" => D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
            "Optimization" => D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION.0 as u32,
            "BorderMode" => D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
            _ => return Err(E_INVALIDARG.into()),
        };
        // SAFETY: Con trỏ đầu ra hợp lệ theo hợp đồng COM.
        unsafe {
            *index = idx;
            *mapping = GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT;
        }
        Ok(())
    }

    fn GetPropertyCount(&self) -> windows::core::Result<u32> {
        Ok(3)
    }

    fn GetProperty(&self, index: u32) -> windows::core::Result<IPropertyValue> {
        match index {
            0 => PropertyValue::CreateSingle(self.blur_amount)?.cast(),
            1 => PropertyValue::CreateUInt32(D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED.0 as u32)?.cast(),
            2 => PropertyValue::CreateUInt32(D2D1_BORDER_MODE_HARD.0 as u32)?.cast(),
            _ => Err(E_INVALIDARG.into()),
        }
    }

    fn GetSource(&self, index: u32) -> windows::core::Result<IGraphicsEffectSource> {
        if index == 0 {
            self.source.resolve()
        } else {
            Err(E_INVALIDARG.into())
        }
    }

    fn GetSourceCount(&self) -> windows::core::Result<u32> {
        Ok(1)
    }
}

pub struct GlassBrush {
    backdrop: CompositionBackdropBrush,
    pub brush: CompositionBrush,
    /// Độ mờ được yêu cầu, chưa giới hạn, để bên gọi so xem có phải tạo lại không.
    pub sigma: f32,
}

impl GlassBrush {
    pub fn create(comp: &Compositor, blur_amount: f32) -> windows::core::Result<Self> {
        let src_param = CompositionEffectSourceParameter::Create(h!("source"))?;
        let source: IGraphicsEffectSource = src_param.cast()?;
        let effect: IGraphicsEffect = GaussianBlurEffect {
            name: Mutex::new(HSTRING::from("TaskbarUiGlassBlur")),
            blur_amount: blur_amount.clamp(1.0, 48.0),
            source: AgileReference::new(&source)?,
        }
        .into();
        let factory = comp.CreateEffectFactory(&effect)?;
        let effect_brush = factory.CreateBrush()?;
        let backdrop = comp.CreateHostBackdropBrush()?;
        effect_brush.SetSourceParameter(h!("source"), &backdrop)?;
        let brush: CompositionBrush = effect_brush.cast()?;
        Ok(Self {
            backdrop,
            brush,
            sigma: blur_amount,
        })
    }

    /// Kính mờ cho menu và các bảng. Chúng nằm trên cửa sổ ứng dụng, còn thanh luôn nằm trên hình nền; lấy nền
    /// từ hình nền thì chúng mới cùng màu với thanh, không đổi theo cửa sổ nằm dưới.
    pub fn for_panel(comp: &Compositor, blur_amount: f32) -> windows::core::Result<Self> {
        let Ok(backdrop) = comp.TryCreateBlurredWallpaperBackdropBrush() else {
            return Self::create(comp, blur_amount);
        };
        let brush: CompositionBrush = backdrop.cast()?;
        Ok(Self { backdrop, brush, sigma: blur_amount })
    }

    pub fn close(self) {
        let _ = self.brush.Close();
        let _ = self.backdrop.Close();
    }
}
