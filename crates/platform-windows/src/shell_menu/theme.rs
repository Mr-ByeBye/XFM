use std::{cell::RefCell, collections::HashMap, mem::size_of};

use windows::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
    Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, AlphaBlend, BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
        BLENDFUNCTION, CreateCompatibleDC, CreateFontIndirectW, CreateSolidBrush, DEFAULT_GUI_FONT,
        DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS, DT_HIDEPREFIX, DT_RIGHT, DT_SINGLELINE,
        DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, FillRect, GetDC, GetDIBits, GetObjectW,
        GetStockObject, GetTextExtentPoint32W, HBITMAP, HBRUSH, HDC, HGDIOBJ, ReleaseDC,
        ScreenToClient, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
    },
    UI::{
        Controls::{
            DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_CHECKED, ODS_DISABLED, ODS_GRAYED, ODS_NOACCEL,
            ODS_SELECTED, ODT_MENU,
        },
        HiDpi::{GetDpiForWindow, SystemParametersInfoForDpi},
        WindowsAndMessaging::{
            GetClassNameW, GetClientRect, GetMenuItemCount, GetMenuItemInfoW, GetMenuItemRect,
            GetMenuStringW, GetWindowThreadProcessId, HMENU, MENUINFO, MENUITEMINFOW,
            MF_BYPOSITION, MFT_BITMAP, MFT_OWNERDRAW, MFT_SEPARATOR, MIIM_BITMAP, MIIM_DATA,
            MIIM_FTYPE, MIIM_SUBMENU, MIM_BACKGROUND, NONCLIENTMETRICSW, PostMessageW,
            RegisterWindowMessageW, SPI_GETNONCLIENTMETRICS, SetMenuInfo, SetMenuItemInfoW,
            WM_DRAWITEM, WM_MEASUREITEM, WindowFromPoint,
        },
    },
};
use windows::core::w;

struct Brush(HBRUSH);

impl Drop for Brush {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.0.into());
        }
    }
}

struct MenuRow {
    menu: HMENU,
    position: u32,
    original: MENUITEMINFOW,
    label: Vec<u16>,
    bitmap: Option<MenuBitmap>,
    separator: bool,
}

#[derive(Clone, Copy)]
struct ArrowPaint {
    selected: bool,
    muted: bool,
}

struct MenuBitmap {
    handle: HBITMAP,
    width: i32,
    height: i32,
    alpha: u8,
}

impl MenuBitmap {
    fn read(owner: HWND, handle: HBITMAP) -> Option<Self> {
        if handle.0 as usize <= 16 || handle.0 as isize == -1 {
            return None;
        }
        let mut bitmap = BITMAP::default();
        // 只读 Shell 借给菜单的位图,句柄由原菜单及其扩展持有.
        unsafe {
            if GetObjectW(
                handle.into(),
                size_of::<BITMAP>() as i32,
                Some((&mut bitmap as *mut BITMAP).cast()),
            ) == 0
                || !(1..=256).contains(&bitmap.bmWidth)
                || !(1..=256).contains(&bitmap.bmHeight)
            {
                return None;
            }
            let mut alpha = 0;
            if bitmap.bmBitsPixel == 32 {
                let mut info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: bitmap.bmWidth,
                        biHeight: -bitmap.bmHeight,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut pixels = vec![[0u8; 4]; (bitmap.bmWidth * bitmap.bmHeight) as usize];
                let dc = GetDC(Some(owner));
                if !dc.is_invalid() {
                    let lines = GetDIBits(
                        dc,
                        handle,
                        0,
                        bitmap.bmHeight as u32,
                        Some(pixels.as_mut_ptr().cast()),
                        &mut info,
                        DIB_RGB_COLORS,
                    );
                    ReleaseDC(Some(owner), dc);
                    if lines == bitmap.bmHeight && pixels.iter().any(|pixel| pixel[3] != 0) {
                        alpha = AC_SRC_ALPHA as u8;
                    }
                }
            }
            Some(Self {
                handle,
                width: bitmap.bmWidth,
                height: bitmap.bmHeight,
                alpha,
            })
        }
    }

    fn draw(&self, dc: HDC, x: i32, y: i32, size: i32, opacity: u8) {
        let longest = self.width.max(self.height);
        let width = (self.width * size / longest).max(1);
        let height = (self.height * size / longest).max(1);
        // AlphaBlend 保留 Shell 图标的透明通道.还原原来的选入对象后再销毁临时 DC.
        unsafe {
            let source = CreateCompatibleDC(Some(dc));
            if source.is_invalid() {
                return;
            }
            let old = SelectObject(source, self.handle.into());
            if !old.is_invalid() {
                let _ = AlphaBlend(
                    dc,
                    x + (size - width) / 2,
                    y + (size - height) / 2,
                    width,
                    height,
                    source,
                    0,
                    0,
                    self.width,
                    self.height,
                    BLENDFUNCTION {
                        BlendOp: AC_SRC_OVER as u8,
                        BlendFlags: 0,
                        SourceConstantAlpha: opacity,
                        AlphaFormat: self.alpha,
                    },
                );
                SelectObject(source, old);
            }
            let _ = DeleteDC(source);
        }
    }
}

pub(super) struct MenuTheme {
    owner: HWND,
    rows: RefCell<HashMap<usize, Box<MenuRow>>>,
    background: Brush,
    selected: Brush,
    line: Brush,
    arrow_message: u32,
    pending_arrows: RefCell<HashMap<usize, ArrowPaint>>,
    foreground: COLORREF,
    disabled: COLORREF,
    font: HGDIOBJ,
    owns_font: bool,
    scale: u32,
}

impl Drop for MenuTheme {
    fn drop(&mut self) {
        if self.owns_font {
            unsafe {
                let _ = DeleteObject(self.font);
            }
        }
    }
}

pub(super) fn menu_label(menu: HMENU, position: u32) -> String {
    String::from_utf16_lossy(&label_units(menu, position))
}

fn label_units(menu: HMENU, position: u32) -> Vec<u16> {
    unsafe {
        let len = GetMenuStringW(menu, position, None, MF_BYPOSITION).max(0) as usize;
        let mut text = vec![0; len + 1];
        let len = GetMenuStringW(menu, position, Some(&mut text), MF_BYPOSITION).max(0) as usize;
        text.truncate(len);
        text
    }
}

fn color(rgb: u32) -> COLORREF {
    COLORREF((rgb & 0xff00) | ((rgb & 0xff) << 16) | (rgb >> 16))
}

impl MenuTheme {
    pub(super) fn new(owner: HWND, dark: bool) -> Option<Self> {
        let (background, selected, line, foreground, disabled) = if dark {
            (0x202834, 0x344761, 0x3b4758, 0xe8eef7, 0x8692a3)
        } else {
            (0xf8fafc, 0xe1ecfc, 0xd0d9e4, 0x182636, 0x687588)
        };
        // 只在菜单线程创建和使用这些 GDI 对象.画笔与字体在菜单销毁后释放.
        let brush = |value| {
            let handle = unsafe { CreateSolidBrush(color(value)) };
            (!handle.is_invalid()).then_some(Brush(handle))
        };
        let background = brush(background)?;
        let selected = brush(selected)?;
        let line = brush(line)?;
        let scale = unsafe { GetDpiForWindow(owner) }.max(96);
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        let font = unsafe {
            SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS.0,
                metrics.cbSize,
                Some((&mut metrics as *mut NONCLIENTMETRICSW).cast()),
                0,
                scale,
            )
            .ok()
            .map(|()| CreateFontIndirectW(&metrics.lfMenuFont))
        }
        .filter(|font| !font.is_invalid());
        Some(Self {
            owner,
            rows: Default::default(),
            background,
            selected,
            line,
            arrow_message: unsafe { RegisterWindowMessageW(w!("XFM.PaintShellMenuArrows")) },
            pending_arrows: Default::default(),
            foreground: color(foreground),
            disabled: color(disabled),
            font: font.map_or_else(|| unsafe { GetStockObject(DEFAULT_GUI_FONT) }, Into::into),
            owns_font: font.is_some(),
            scale,
        })
    }

    fn pixels(&self, value: i32) -> i32 {
        value * self.scale as i32 / 96
    }

    pub(super) fn apply(&self, menu: HMENU) {
        let settings = MENUINFO {
            cbSize: size_of::<MENUINFO>() as u32,
            fMask: MIM_BACKGROUND,
            hbrBack: self.background.0,
            ..Default::default()
        };
        self.restore(menu);
        // 有些扩展用普通菜单项并附带数据.绘制期间保留原件,交回扩展前还原.
        unsafe {
            if SetMenuInfo(menu, &settings).is_err() {
                return;
            }
            for index in 0..GetMenuItemCount(Some(menu)).max(0) as u32 {
                let mut item = MENUITEMINFOW {
                    cbSize: size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_FTYPE | MIIM_DATA | MIIM_BITMAP | MIIM_SUBMENU,
                    ..Default::default()
                };
                if GetMenuItemInfoW(menu, index, true, &mut item).is_err()
                    || item.fType.contains(MFT_OWNERDRAW)
                    || item.fType.contains(MFT_BITMAP)
                {
                    continue;
                }
                let separator = item.fType.contains(MFT_SEPARATOR);
                let label = label_units(menu, index);
                if label.is_empty() && !separator {
                    continue;
                }
                let row = Box::new(MenuRow {
                    menu,
                    position: index,
                    original: item,
                    label,
                    bitmap: MenuBitmap::read(self.owner, item.hbmpItem),
                    separator,
                });
                let key = (&*row as *const MenuRow) as usize;
                item.fMask = MIIM_FTYPE | MIIM_DATA | MIIM_BITMAP;
                item.fType |= MFT_OWNERDRAW;
                item.dwItemData = key;
                item.hbmpItem = HBITMAP::default();
                if SetMenuItemInfoW(menu, index, true, &item).is_ok() {
                    self.rows.borrow_mut().insert(key, row);
                }
            }
        }
    }

    pub(super) fn restore(&self, menu: HMENU) {
        let mut rows = self.rows.borrow_mut();
        if !rows.values().any(|row| row.menu == menu) {
            return;
        }
        let mut failed = Vec::new();
        // 按当前菜单顺序查找交给系统的绘制数据,允许扩展移动或移除项目.
        unsafe {
            for position in 0..GetMenuItemCount(Some(menu)).max(0) as u32 {
                let mut current = MENUITEMINFOW {
                    cbSize: size_of::<MENUITEMINFOW>() as u32,
                    fMask: MIIM_DATA,
                    ..Default::default()
                };
                if GetMenuItemInfoW(menu, position, true, &mut current).is_ok()
                    && let Some(row) = rows.get(&current.dwItemData)
                    && row.menu == menu
                {
                    let mut original = row.original;
                    original.fMask = MIIM_FTYPE | MIIM_DATA | MIIM_BITMAP;
                    if SetMenuItemInfoW(menu, position, true, &original).is_err() {
                        failed.push(current.dwItemData);
                    }
                }
            }
        }
        rows.retain(|key, row| row.menu != menu || failed.contains(key));
        self.pending_arrows
            .borrow_mut()
            .retain(|key, _| rows.contains_key(key));
    }

    fn schedule_arrow(&self, key: usize, state: ArrowPaint) {
        if self.arrow_message == 0 {
            return;
        }
        let mut pending = self.pending_arrows.borrow_mut();
        let post = pending.is_empty();
        pending.insert(key, state);
        // TrackPopupMenuEx 自己在 WM_DRAWITEM 返回后画箭头.让同一线程处理下一条消息再重画.
        if post
            && unsafe { PostMessageW(Some(self.owner), self.arrow_message, WPARAM(0), LPARAM(0)) }
                .is_err()
        {
            pending.clear();
        }
    }

    pub(super) fn paint_pending_arrows(&self, message: u32) -> bool {
        if self.arrow_message == 0 || message != self.arrow_message {
            return false;
        }
        let pending = std::mem::take(&mut *self.pending_arrows.borrow_mut());
        let rows = self.rows.borrow();
        for (key, paint) in pending {
            if let Some(row) = rows.get(&key) {
                self.paint_arrow(row, key, paint);
            }
        }
        true
    }

    fn paint_arrow(&self, row: &MenuRow, key: usize, paint: ArrowPaint) {
        // 绘制延后时菜单可能已关闭或重建,只处理仍可见且属于当前菜单线程的原生弹窗.
        unsafe {
            let mut item = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_DATA,
                ..Default::default()
            };
            let mut rect = RECT::default();
            if GetMenuItemInfoW(row.menu, row.position, true, &mut item).is_err()
                || item.dwItemData != key
                || GetMenuItemRect(None, row.menu, row.position, &mut rect).is_err()
            {
                return;
            }
            let popup = WindowFromPoint(POINT {
                x: rect.left + self.pixels(10),
                y: (rect.top + rect.bottom) / 2,
            });
            let mut class = [0u16; 8];
            let class_len = GetClassNameW(popup, &mut class) as usize;
            let popup_class = w!("#32768");
            let popup_class = popup_class.as_wide();
            if class_len != popup_class.len()
                || &class[..class_len] != popup_class
                || GetWindowThreadProcessId(popup, None)
                    != GetWindowThreadProcessId(self.owner, None)
            {
                return;
            }
            let mut origin = POINT::default();
            let mut client = RECT::default();
            if !ScreenToClient(popup, &mut origin).as_bool()
                || GetClientRect(popup, &mut client).is_err()
            {
                return;
            }
            let right = rect.right + origin.x;
            let y = (rect.top + rect.bottom) / 2 + origin.y;
            let height = self.pixels(7);
            let mut patch = RECT {
                left: right - self.pixels(18),
                top: y - height,
                right: right - self.pixels(3),
                bottom: y + height,
            };
            if patch.left < client.left
                || patch.right > client.right
                || patch.top < client.top
                || patch.bottom > client.bottom
            {
                return;
            }
            let dc = GetDC(Some(popup));
            if dc.is_invalid() {
                return;
            }
            FillRect(
                dc,
                &patch,
                if paint.selected {
                    self.selected.0
                } else {
                    self.background.0
                },
            );
            let old_font = SelectObject(dc, self.font);
            let old_bk = SetBkMode(dc, TRANSPARENT);
            let old_color = SetTextColor(
                dc,
                if paint.muted {
                    self.disabled
                } else {
                    self.foreground
                },
            );
            DrawTextW(
                dc,
                &mut [u16::from(b'>')],
                &mut patch,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            SetTextColor(dc, old_color);
            SetBkMode(
                dc,
                windows::Win32::Graphics::Gdi::BACKGROUND_MODE(old_bk as u32),
            );
            SelectObject(dc, old_font);
            ReleaseDC(Some(popup), dc);
        }
    }

    pub(super) fn handle_draw(&self, message: u32, param: LPARAM) -> Option<LRESULT> {
        if param.0 == 0 {
            return None;
        }
        // WM_*ITEM 结构体在该次回调内有效.只处理窗口菜单中由本模块登记的行.
        unsafe {
            match message {
                WM_MEASUREITEM => {
                    let item = &mut *(param.0 as *mut MEASUREITEMSTRUCT);
                    if item.CtlType != ODT_MENU {
                        return None;
                    }
                    let rows = self.rows.borrow();
                    let row = rows.get(&item.itemData)?;
                    let dc = GetDC(Some(self.owner));
                    let mut text = SIZE::default();
                    if !dc.is_invalid() {
                        let old = SelectObject(dc, self.font);
                        let _ = GetTextExtentPoint32W(dc, &row.label, &mut text);
                        SelectObject(dc, old);
                        ReleaseDC(Some(self.owner), dc);
                    }
                    item.itemWidth = (text.cx + self.pixels(68)) as u32;
                    item.itemHeight = if row.separator {
                        self.pixels(7)
                    } else {
                        (text.cy + self.pixels(8)).max(self.pixels(25))
                    } as u32;
                }
                WM_DRAWITEM => {
                    let item = &*(param.0 as *const DRAWITEMSTRUCT);
                    if item.CtlType != ODT_MENU {
                        return None;
                    }
                    let rows = self.rows.borrow();
                    self.draw(item, rows.get(&item.itemData)?)?;
                }
                _ => return None,
            }
        }
        Some(LRESULT(1))
    }

    fn draw(&self, item: &DRAWITEMSTRUCT, row: &MenuRow) -> Option<()> {
        let dc: HDC = item.hDC;
        if dc.is_invalid() {
            return None;
        }
        let rect = item.rcItem;
        // 只在系统提供的菜单绘制上下文内访问 GDI 对象,绘制后恢复原字体和文本属性.
        unsafe {
            let selected = item.itemState.0 & ODS_SELECTED.0 != 0;
            let background = if selected {
                self.selected.0
            } else {
                self.background.0
            };
            FillRect(dc, &rect, background);
            if row.separator {
                let y = (rect.top + rect.bottom) / 2;
                FillRect(
                    dc,
                    &RECT {
                        top: y,
                        bottom: y + 1,
                        left: rect.left + self.pixels(8),
                        right: rect.right - self.pixels(8),
                    },
                    self.line.0,
                );
                return Some(());
            }
            let old_font = SelectObject(dc, self.font);
            let old_bk = SetBkMode(dc, TRANSPARENT);
            let muted = item.itemState.0 & (ODS_DISABLED.0 | ODS_GRAYED.0) != 0;
            let old_color = SetTextColor(
                dc,
                if muted {
                    self.disabled
                } else {
                    self.foreground
                },
            );
            let variant = DT_SINGLELINE
                | DT_VCENTER
                | if item.itemState.0 & ODS_NOACCEL.0 != 0 {
                    DT_HIDEPREFIX
                } else {
                    Default::default()
                };
            if item.itemState.0 & ODS_CHECKED.0 != 0 {
                let mut area = RECT {
                    left: rect.left + self.pixels(7),
                    ..rect
                };
                DrawTextW(dc, &mut ['✓' as u16], &mut area, variant);
            } else if let Some(bitmap) = &row.bitmap {
                let size = self.pixels(16);
                bitmap.draw(
                    dc,
                    rect.left + self.pixels(7),
                    (rect.top + rect.bottom - size) / 2,
                    size,
                    if muted { 120 } else { 255 },
                );
            }
            let mut columns = row.label.splitn(2, |&unit| unit == b'\t' as u16);
            let mut text = columns.next()?.to_vec();
            let mut area = RECT {
                left: rect.left + self.pixels(30),
                right: rect.right - self.pixels(24),
                ..rect
            };
            DrawTextW(dc, &mut text, &mut area, variant | DT_END_ELLIPSIS);
            if let Some(shortcut) = columns.next() {
                DrawTextW(dc, &mut shortcut.to_vec(), &mut area, variant | DT_RIGHT);
            }
            if !row.original.hSubMenu.is_invalid() {
                self.schedule_arrow(item.itemData, ArrowPaint { selected, muted });
            }
            SetTextColor(dc, old_color);
            SetBkMode(
                dc,
                windows::Win32::Graphics::Gdi::BACKGROUND_MODE(old_bk as u32),
            );
            SelectObject(dc, old_font);
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::{
        Win32::UI::WindowsAndMessaging::{
            AppendMenuW, CreatePopupMenu, GetDesktopWindow, InsertMenuW, MF_STRING,
        },
        core::w,
    };

    #[test]
    fn themes_submenu_rows_with_extension_data_and_preserves_that_data() {
        let theme = MenuTheme::new(unsafe { GetDesktopWindow() }, true).unwrap();
        // 测试使用自己的内存菜单,不执行系统或第三方命令.
        unsafe {
            let menu = super::super::Menu(CreatePopupMenu().unwrap());
            AppendMenuW(menu.0, MF_STRING, 1, w!("Extension command")).unwrap();
            let item = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_FTYPE | MIIM_DATA,
                dwItemData: 42,
                ..Default::default()
            };
            SetMenuItemInfoW(menu.0, 0, true, &item).unwrap();
            theme.apply(menu.0);
            let mut styled = item;
            GetMenuItemInfoW(menu.0, 0, true, &mut styled).unwrap();
            assert!(styled.fType.contains(MFT_OWNERDRAW));
            InsertMenuW(menu.0, 0, MF_BYPOSITION | MF_STRING, 2, w!("New item")).unwrap();
            theme.restore(menu.0);
            GetMenuItemInfoW(menu.0, 1, true, &mut styled).unwrap();
            assert_eq!(styled.fType, item.fType);
            assert_eq!(styled.dwItemData, 42);
        }
    }
}
