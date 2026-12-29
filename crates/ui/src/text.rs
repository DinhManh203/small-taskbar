//! Đo và dựng bố cục chữ bằng DirectWrite với chữ số rộng đều (`tnum`) và cắt dấu `…`.

use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory,
    IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout, IDWriteTypography,
};
use windows::core::w;

pub struct TextEngine {
    factory: IDWriteFactory,
    tabular: IDWriteTypography,
    pub app_fmt: IDWriteTextFormat,
    pub status_fmt: IDWriteTextFormat,
    pub clock_fmt: IDWriteTextFormat,
    pub date_fmt: IDWriteTextFormat,
    pub menu_fmt: IDWriteTextFormat,
    pub tip_fmt: IDWriteTextFormat,
}

impl TextEngine {
    pub fn new() -> windows::core::Result<Self> {
        // SAFETY: Tạo IDWriteFactory dùng chung.
        let factory: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        // SAFETY: Bật `tnum` để số đồng hồ và % âm lượng không giật ngang.
        let tabular = unsafe {
            let typo = factory.CreateTypography()?;
            typo.AddFontFeature(DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            })?;
            typo
        };

        let make = |size: f32,
                    weight,
                    align: DWRITE_TEXT_ALIGNMENT,
                    ellipsis: bool|
         -> windows::core::Result<IDWriteTextFormat> {
            // SAFETY: Tạo TextFormat hợp lệ từ factory đang sống.
            unsafe {
                let fmt = factory.CreateTextFormat(
                    w!("Segoe UI Variable Text"),
                    None,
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

        Ok(Self {
            app_fmt: make(12.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, true)?,
            status_fmt: make(11.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, false)?,
            clock_fmt: make(13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER, false)?,
            date_fmt: make(11.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER, false)?,
            menu_fmt: make(12.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, true)?,
            tip_fmt: make(12.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING, true)?,
            factory,
            tabular,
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
