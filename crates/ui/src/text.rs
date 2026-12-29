//! Đo và dựng bố cục chữ bằng DirectWrite kèm font nhúng `Hanken Grotesk` (SIL OFL 1.1, Latin + Tiếng Việt)
//! và bật chữ số rộng đều (`tnum`).

use taskbar_core::notices::LINE;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_LINE_SPACING_METHOD_UNIFORM, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_WORD_WRAPPING_WRAP,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory,
    IDWriteFactory, IDWriteFactory5, IDWriteFontCollection, IDWriteInMemoryFontFileLoader,
    IDWriteTextFormat, IDWriteTextLayout, IDWriteTypography,
};
use windows::Foundation::Numerics::Vector2;
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, ID2D1Brush, ID2D1RenderTarget,
};
use windows::core::{BOOL, Interface, PCWSTR, w};

static FONT_LATIN: &[u8] = include_bytes!("../assets/hanken-grotesk-latin.ttf");
static FONT_VIET: &[u8] = include_bytes!("../assets/hanken-grotesk-vietnamese.ttf");

pub struct TextEngine {
    factory: IDWriteFactory,
    tabular: IDWriteTypography,
    _font_loader: Option<IDWriteInMemoryFontFileLoader>,
    pub app_fmt: IDWriteTextFormat,
    pub status_fmt: IDWriteTextFormat,
    pub clock_fmt: IDWriteTextFormat,
    pub date_fmt: IDWriteTextFormat,
    pub menu_fmt: IDWriteTextFormat,
    pub tip_fmt: IDWriteTextFormat,
    pub heading_fmt: IDWriteTextFormat,
    pub big_clock_fmt: IDWriteTextFormat,
    pub small_fmt: IDWriteTextFormat,
    /// Chữ nhỏ canh phải.
    pub age_fmt: IDWriteTextFormat,
    /// Đoạn văn tự xuống dòng, cao đúng `notices::LINE` mỗi dòng.
    pub body_fmt: IDWriteTextFormat,
    /// Số trong chấm tròn trên chuông.
    pub badge_fmt: IDWriteTextFormat,
    /// Tên app dưới icon trong lưới Start: căn giữa, cắt bằng dấu "…".
    pub tile_fmt: IDWriteTextFormat,
    /// Bộ icon hệ thống của Windows, cỡ 14 và cỡ 9 (mũi tên).
    pub icon_fmt: IDWriteTextFormat,
    pub icon_small_fmt: IDWriteTextFormat,
    /// Nút trên dock, cân với icon ứng dụng.
    pub icon_dock_fmt: IDWriteTextFormat,
    /// Khung chi tiết của kết quả không có icon riêng.
    pub icon_big_fmt: IDWriteTextFormat,
}

fn load_hanken(factory: &IDWriteFactory) -> Option<(IDWriteInMemoryFontFileLoader, IDWriteFontCollection)> {
    let f5: IDWriteFactory5 = factory.cast().ok()?;
    // SAFETY: Nạp hai file TTF `'static` vào `IDWriteInMemoryFontFileLoader` rồi tạo FontCollection nội bộ.
    unsafe {
        let loader = f5.CreateInMemoryFontFileLoader().ok()?;
        f5.RegisterFontFileLoader(&loader).ok()?;
        let builder = f5.CreateFontSetBuilder().ok()?;
        for bytes in [FONT_LATIN, FONT_VIET] {
            let file = loader
                .CreateInMemoryFontFileReference(factory, bytes.as_ptr().cast(), bytes.len() as u32, None)
                .ok()?;
            builder.AddFontFile(&file).ok()?;
        }
        let set = builder.CreateFontSet().ok()?;
        let collection: IDWriteFontCollection = f5.CreateFontCollectionFromFontSet(&set).ok()?.cast().ok()?;
        Some((loader, collection))
    }
}

/// Windows 11 có `Segoe Fluent Icons`; Windows 10 chỉ có `Segoe MDL2 Assets` với cùng mã ký tự.
fn icon_font(factory: &IDWriteFactory) -> PCWSTR {
    let fluent = w!("Segoe Fluent Icons");
    let mut fonts: Option<IDWriteFontCollection> = None;
    let (mut index, mut exists) = (0u32, BOOL(0));
    // SAFETY: Tra tên font trong bộ font hệ thống; mọi con trỏ ra đều nằm trên stack.
    unsafe {
        if factory.GetSystemFontCollection(&mut fonts, false).is_ok()
            && let Some(fonts) = &fonts
        {
            let _ = fonts.FindFamilyName(fluent, &mut index, &mut exists);
        }
    }
    if exists.as_bool() { fluent } else { w!("Segoe MDL2 Assets") }
}

impl TextEngine {
    /// Vẽ một dòng chữ (hoặc icon) trong khung `(x, y, w, h)`; canh lề theo `fmt`.
    pub fn draw(
        &self,
        rt: &ID2D1RenderTarget,
        text: &str,
        fmt: &IDWriteTextFormat,
        (x, y, w, h): (f32, f32, f32, f32),
        brush: &ID2D1Brush,
    ) {
        if let Ok(tl) = self.layout(text, fmt, w, h, true) {
            // SAFETY: `rt` đang trong `BeginDraw`, layout và brush sống suốt lời gọi.
            unsafe { rt.DrawTextLayout(Vector2 { x, y }, &tl, brush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT) };
        }
    }

    pub fn new() -> windows::core::Result<Self> {
        // SAFETY: Tạo IDWriteFactory dùng chung.
        let factory: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        // SAFETY: Bật `tnum` để số đồng hồ, CPU/RAM và % âm lượng không giật ngang.
        let tabular = unsafe {
            let typo = factory.CreateTypography()?;
            typo.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            })?;
            typo
        };

        let loaded = load_hanken(&factory);
        let (loader_keep, collection, family) = match loaded {
            Some((loader, col)) => (Some(loader), Some(col), w!("Hanken Grotesk")),
            None => (None, None, w!("Segoe UI Variable Text")),
        };

        let make = |size: f32,
                    weight,
                    align: DWRITE_TEXT_ALIGNMENT,
                    ellipsis: bool|
         -> windows::core::Result<IDWriteTextFormat> {
            // SAFETY: Tạo TextFormat hợp lệ với FontCollection nhúng (hoặc font hệ thống dự phòng).
            unsafe {
                let fmt = factory.CreateTextFormat(
                    family,
                    collection.as_ref(),
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("vi-VN"),
                )?;
                fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                fmt.SetTextAlignment(align)?;
                fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                if ellipsis {
                    let sign = factory.CreateEllipsisTrimmingSign(&fmt)?;
                    fmt.SetTrimming(
                        &DWRITE_TRIMMING {
                            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                            delimiter: 0,
                            delimiterCount: 0,
                        },
                        &sign,
                    )?;
                }
                Ok(fmt)
            }
        };

        let icon_family = icon_font(&factory);
        let icon = |size: f32| -> windows::core::Result<IDWriteTextFormat> {
            // SAFETY: Tạo TextFormat từ font icon có sẵn của hệ thống.
            unsafe {
                let fmt = factory.CreateTextFormat(
                    icon_family,
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-US"),
                )?;
                fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                Ok(fmt)
            }
        };

        Ok(Self {
            icon_fmt: icon(14.0)?,
            icon_small_fmt: icon(9.0)?,
            icon_dock_fmt: icon(18.0)?,
            icon_big_fmt: icon(36.0)?,
            app_fmt: make(12.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING, true)?,
            status_fmt: make(11.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING, false)?,
            clock_fmt: make(12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER, false)?,
            date_fmt: make(11.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER, false)?,
            menu_fmt: make(12.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING, true)?,
            tip_fmt: make(12.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING, true)?,
            heading_fmt: make(13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING, true)?,
            big_clock_fmt: make(28.0, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING, false)?,
            tile_fmt: make(11.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER, true)?,
            age_fmt: make(11.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING, false)?,
            body_fmt: {
                let fmt = make(12.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, true)?;
                // SAFETY: Đổi cách xuống dòng của định dạng vừa tạo.
                unsafe {
                    fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
                    fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;
                    fmt.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, LINE, LINE * 0.78)?;
                }
                fmt
            },
            badge_fmt: make(8.5, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER, false)?,
            small_fmt: make(11.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER, false)?,
            factory,
            tabular,
            _font_loader: loader_keep,
        })
    }

    pub fn layout(
        &self,
        text: &str,
        fmt: &IDWriteTextFormat,
        w: f32,
        h: f32,
        tabular: bool,
    ) -> windows::core::Result<IDWriteTextLayout> {
        let utf16: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: `utf16`, `fmt` và `tabular` sống suốt lời gọi.
        unsafe {
            let layout = self.factory.CreateTextLayout(&utf16, fmt, w.max(1.0), h.max(1.0))?;
            if tabular && !utf16.is_empty() {
                layout.SetTypography(
                    &self.tabular,
                    DWRITE_TEXT_RANGE {
                        startPosition: 0,
                        length: utf16.len() as u32,
                    },
                )?;
            }
            Ok(layout)
        }
    }

    /// Số dòng của đoạn `text` khi xuống dòng trong bề rộng `w`, nhiều nhất `max`.
    pub fn count_lines(&self, text: &str, w: f32, max: u32) -> u32 {
        if text.is_empty() {
            return 0;
        }
        let Ok(layout) = self.layout(text, &self.body_fmt, w, 10_000.0, false) else {
            return 1;
        };
        let mut m = DWRITE_TEXT_METRICS::default();
        // SAFETY: `layout` và `m` hợp lệ.
        let _ = unsafe { layout.GetMetrics(&mut m) };
        m.lineCount.clamp(1, max)
    }

    pub fn measure_width(&self, text: &str, fmt: &IDWriteTextFormat, max_w: f32) -> f32 {
        let Ok(layout) = self.layout(text, fmt, max_w, 32.0, false) else {
            return 0.0;
        };
        let mut m = DWRITE_TEXT_METRICS::default();
        // SAFETY: `layout` và `m` hợp lệ.
        if unsafe { layout.GetMetrics(&mut m) }.is_ok() {
            m.widthIncludingTrailingWhitespace
        } else {
            0.0
        }
    }
}
