from __future__ import annotations

import ctypes
import json
import os
import queue
import re
import shutil
import subprocess
import sys
import threading
from pathlib import Path

from PySide6.QtCore import QEvent, QObject, QPoint, QRect, QRectF, Qt, QTimer, QUrl, Signal
from PySide6.QtGui import (
    QAction,
    QColor,
    QDesktopServices,
    QFont,
    QIcon,
    QPainterPath,
    QPalette,
    QPixmap,
    QRegion,
)
from PySide6.QtWidgets import (
    QAbstractItemView,
    QApplication,
    QCheckBox,
    QComboBox,
    QDialog,
    QDialogButtonBox,
    QFileDialog,
    QFormLayout,
    QFrame,
    QGraphicsDropShadowEffect,
    QGridLayout,
    QGroupBox,
    QHBoxLayout,
    QHeaderView,
    QLabel,
    QLineEdit,
    QListWidget,
    QListWidgetItem,
    QMainWindow,
    QMessageBox,
    QPlainTextEdit,
    QProgressBar,
    QPushButton,
    QScrollArea,
    QSizePolicy,
    QSpinBox,
    QSplitter,
    QStackedWidget,
    QStyledItemDelegate,
    QTableWidget,
    QTableWidgetItem,
    QTabWidget,
    QVBoxLayout,
    QWidget,
)

from Scripts.application import ROOT, ArtController
from Scripts.Platform.runtime import CAPABILITIES, process_options
from Scripts.version import APP_VERSION


# ---------------------------------------------------------------------------
# Windows 11 Native DWM Acrylic & Rounded Corners Helper
# ---------------------------------------------------------------------------
def _apply_win11_glass(widget: QWidget, dark: bool) -> bool:
    """Enable Windows 11 native DWM rounded corners and Acrylic backdrop when available."""
    if sys.platform != "win32":
        return False
    try:
        hwnd = int(widget.winId())
        dwmapi = ctypes.windll.dwmapi
        # Immersive dark mode (20)
        dark_val = ctypes.c_int(1 if dark else 0)
        dwmapi.DwmSetWindowAttribute(hwnd, 20, ctypes.byref(dark_val), ctypes.sizeof(dark_val))
        # Rounded corners (33 -> DWMWCP_ROUND = 2)
        corner_val = ctypes.c_int(2)
        dwmapi.DwmSetWindowAttribute(hwnd, 33, ctypes.byref(corner_val), ctypes.sizeof(corner_val))
        # System backdrop (38 -> 3 = Transient Acrylic, fallback 2 = Mica)
        backdrop_val = ctypes.c_int(3)
        res = dwmapi.DwmSetWindowAttribute(
            hwnd, 38, ctypes.byref(backdrop_val), ctypes.sizeof(backdrop_val)
        )
        if res != 0:
            backdrop_val = ctypes.c_int(2)
            dwmapi.DwmSetWindowAttribute(
                hwnd, 38, ctypes.byref(backdrop_val), ctypes.sizeof(backdrop_val)
            )
        return True
    except Exception:
        return False


def _fmt_size(size: int | float | str | None) -> str:
    if size is None or size == "":
        return "-"
    if isinstance(size, str):
        return size
    val = float(size)
    for unit in ("B", "KB", "MB", "GB", "TB"):
        if val < 1024.0 or unit == "TB":
            return f"{val:.2f} {unit}" if unit != "B" else f"{int(val)} B"
        val /= 1024.0
    return str(size)


def _image_format(path: str | Path) -> str:
    try:
        from Scripts.Primary.ImageTools import get_file_type

        return str(get_file_type(str(path)) or "")
    except Exception:
        return ""


FORMAT_NAMES = {
    "ext": "EXT4", "erofs": "EROFS", "sparse": "Sparse", "boot": "Boot",
    "vendor_boot": "Vendor boot", "payload": "Payload", "super": "Super",
    "dat": "DAT", "dat.br": "DAT.BR", "win": "WIN", "zip": "ROM ZIP",
    "unknown": "未识别",
}


def format_text(fmt: str | None) -> str:
    value = str(fmt or "").strip()
    return FORMAT_NAMES.get(value.lower(), value or "未识别")


def image_label(name: str, fmt: str | None) -> str:
    return f"{name}（{format_text(fmt)}）"


STATE_NAMES = {
    "new": "可用", "incomplete": "未初始化", "unsupported": "旧版布局",
    "invalid": "无效", "empty": "空工程",
}


def state_text(state: str | None) -> str:
    value = str(state or "")
    return STATE_NAMES.get(value, value or "-")


def _add_soft_shadow(widget: QWidget, blur: int = 24, y_offset: int = 6, alpha: int = 30) -> None:
    eff = QGraphicsDropShadowEffect(widget)
    eff.setBlurRadius(blur)
    eff.setOffset(0, y_offset)
    eff.setColor(QColor(15, 23, 42, alpha))
    widget.setGraphicsEffect(eff)


# ---------------------------------------------------------------------------
# Styled ComboBox (Fixes Qt Fusion popup QSS bypass)
# ---------------------------------------------------------------------------
class StyledComboBox(QComboBox):
    def __init__(self, parent: QWidget | None = None):
        super().__init__(parent)
        self.setItemDelegate(QStyledItemDelegate(self))

    def showPopup(self) -> None:
        view = self.view()
        if view is not None:
            fm = self.fontMetrics()
            max_w = max((fm.horizontalAdvance(self.itemText(i)) for i in range(self.count())), default=100)
            view.setMinimumWidth(max(self.width(), max_w + 42))
        super().showPopup()


# ---------------------------------------------------------------------------
# Liquid Glass Theme QSS & Palette
# ---------------------------------------------------------------------------
def build_qss(theme: str) -> str:
    dark = theme == "dark"
    if not dark:
        return """
        * {
            font-family: "Microsoft YaHei UI", "Segoe UI", sans-serif;
            font-size: 13px;
            color: #0f172a;
        }
        QMainWindow, QWidget#windowShell {
            background: qlineargradient(x1:0, y1:0, x2:1, y2:1,
                stop:0 #dbeafe, stop:0.45 #ede9fe, stop:1 #ccfbf1);
        }
        QFrame#titlebar {
            background: rgba(255, 255, 255, 145);
            border-bottom: 1px solid rgba(255, 255, 255, 190);
        }
        QFrame#sidebar, QFrame#glassPanel, QGroupBox#glassCard {
            background: rgba(255, 255, 255, 165);
            border: 1px solid rgba(255, 255, 255, 220);
            border-radius: 16px;
        }
        QFrame#glassPill {
            background: rgba(255, 255, 255, 185);
            border: 1px solid rgba(255, 255, 255, 230);
            border-radius: 16px;
        }
        QPushButton {
            background: rgba(255, 255, 255, 195);
            border: 1px solid rgba(203, 213, 225, 190);
            border-radius: 14px;
            padding: 6px 14px;
            color: #0f172a;
            font-weight: 500;
        }
        QPushButton:hover {
            background: rgba(255, 255, 255, 240);
            border-color: rgba(148, 163, 184, 220);
        }
        QPushButton:disabled {
            opacity: 0.45;
            color: #94a3b8;
        }
        QPushButton#primary {
            background: qlineargradient(x1:0, y1:0, x2:0, y2:1,
                stop:0 #3b82f6, stop:1 #2563eb);
            border: 1px solid rgba(147, 197, 253, 200);
            color: #ffffff;
            font-weight: 600;
        }
        QPushButton#primary:hover {
            background: qlineargradient(x1:0, y1:0, x2:0, y2:1,
                stop:0 #2563eb, stop:1 #1d4ed8);
        }
        QFrame#segBar {
            background: rgba(255, 255, 255, 150);
            border: 1px solid rgba(255, 255, 255, 220);
            border-radius: 18px;
        }
        QPushButton#segBtn {
            background: transparent;
            border: none;
            border-radius: 14px;
            padding: 6px 14px;
            color: #475569;
            font-weight: 500;
        }
        QPushButton#segBtn:hover {
            background: rgba(255, 255, 255, 120);
            color: #0f172a;
        }
        QPushButton#segBtn[active="true"] {
            background: rgba(255, 255, 255, 235);
            color: #1d4ed8;
            font-weight: 600;
            border: 1px solid rgba(255, 255, 255, 250);
        }
        QPushButton#navBtn {
            background: transparent;
            border: 1px solid transparent;
            border-radius: 12px;
            padding: 9px 12px;
            text-align: left;
            color: #334155;
            font-weight: 500;
        }
        QPushButton#navBtn:hover {
            background: rgba(255, 255, 255, 130);
            color: #0f172a;
        }
        QPushButton#navBtn[active="true"] {
            background: rgba(255, 255, 255, 225);
            border: 1px solid rgba(255, 255, 255, 250);
            color: #2563eb;
            font-weight: 600;
        }
        QPushButton#danger {
            background: rgba(244, 63, 94, 28);
            border: 1px solid rgba(244, 63, 94, 75);
            color: #e11d48;
            font-weight: 600;
        }
        QPushButton#danger:hover {
            background: rgba(244, 63, 94, 48);
        }
        QPushButton#winCtrl {
            background: transparent;
            border: none;
            border-radius: 8px;
            padding: 0px;
            color: #475569;
            font-size: 13px;
        }
        QPushButton#winCtrl:hover {
            background: rgba(15, 23, 42, 18);
        }
        QPushButton#winClose {
            background: transparent;
            border: none;
            border-radius: 8px;
            padding: 0px;
            color: #475569;
            font-size: 14px;
        }
        QPushButton#winClose:hover {
            background: #ef4444;
            color: #ffffff;
        }
        QLineEdit, QComboBox, QSpinBox {
            background: rgba(255, 255, 255, 210);
            border: 1px solid rgba(203, 213, 225, 210);
            border-radius: 10px;
            padding: 5px 10px;
            color: #0f172a;
        }
        QLineEdit:focus, QComboBox:focus, QSpinBox:focus {
            border: 1.5px solid #3b82f6;
        }
        QComboBox::drop-down {
            border: none;
            width: 22px;
        }
        QComboBox QAbstractItemView {
            background: #ffffff;
            border: 1px solid #cbd5e1;
            border-radius: 10px;
            selection-background-color: #dbeafe;
            selection-color: #1d4ed8;
            padding: 4px;
            outline: 0;
        }
        QTableWidget, QListWidget {
            background: rgba(255, 255, 255, 130);
            alternate-background-color: rgba(241, 245, 249, 130);
            border: 1px solid rgba(226, 232, 240, 180);
            border-radius: 12px;
            gridline-color: transparent;
            selection-background-color: rgba(59, 130, 246, 38);
            selection-color: #0f172a;
            outline: 0;
        }
        QHeaderView::section {
            background: rgba(248, 250, 252, 210);
            border: none;
            border-bottom: 1px solid rgba(203, 213, 225, 180);
            padding: 7px 10px;
            font-weight: 600;
            color: #475569;
        }
        QLabel#pageTitle { font-size: 17px; font-weight: 700; color: #0f172a; }
        QLabel#muted { font-size: 12px; color: #64748b; }
        QLabel#statValue { font-size: 22px; font-weight: 700; color: #2563eb; }
        QLabel#badgeGreen {
            background: rgba(16, 185, 129, 32);
            color: #047857;
            border-radius: 10px;
            padding: 2px 8px;
            font-size: 11px;
            font-weight: 600;
        }
        QLabel#versionBadge {
            background: rgba(255, 255, 255, 190);
            border: 1px solid rgba(203, 213, 225, 170);
            border-radius: 9px;
            padding: 1px 7px;
            font-size: 11px;
            font-family: Consolas, monospace;
            color: #475569;
        }
        QFrame#consoleDrawer {
            background: rgba(15, 23, 42, 228);
            border: 1px solid rgba(255, 255, 255, 45);
            border-radius: 14px;
        }
        QFrame#consoleDrawer QLabel { color: #e2e8f0; }
        QPlainTextEdit#consoleLog, QPlainTextEdit#darkMono {
            background: rgba(9, 14, 26, 225);
            color: #cbd5e1;
            border: 1px solid rgba(255, 255, 255, 25);
            border-radius: 10px;
            font-family: Consolas, "JetBrains Mono", monospace;
            font-size: 12px;
            padding: 8px;
        }
        QFrame#dialogPanel {
            background: rgba(248, 250, 255, 242);
            border: 1px solid rgba(255, 255, 255, 250);
            border-radius: 18px;
        }
        QProgressBar {
            background: rgba(255, 255, 255, 35);
            border: none;
            border-radius: 4px;
            max-height: 6px;
        }
        QProgressBar::chunk {
            background: qlineargradient(x1:0, y1:0, x2:1, y2:0, stop:0 #38bdf8, stop:1 #3b82f6);
            border-radius: 4px;
        }
        QScrollArea { background: transparent; border: none; }
        QScrollArea > QWidget > QWidget { background: transparent; }
        """
    return """
        * {
            font-family: "Microsoft YaHei UI", "Segoe UI", sans-serif;
            font-size: 13px;
            color: #e2e8f0;
        }
        QMainWindow, QWidget#windowShell {
            background: qlineargradient(x1:0, y1:0, x2:1, y2:1,
                stop:0 #060b19, stop:0.5 #0d1629, stop:1 #071b24);
        }
        QFrame#titlebar {
            background: rgba(15, 23, 42, 175);
            border-bottom: 1px solid rgba(255, 255, 255, 26);
        }
        QFrame#sidebar, QFrame#glassPanel, QGroupBox#glassCard {
            background: rgba(24, 35, 56, 155);
            border: 1px solid rgba(255, 255, 255, 28);
            border-radius: 16px;
        }
        QFrame#glassPill {
            background: rgba(30, 41, 59, 185);
            border: 1px solid rgba(255, 255, 255, 34);
            border-radius: 16px;
        }
        QFrame#segBar {
            background: rgba(15, 23, 42, 175);
            border: 1px solid rgba(255, 255, 255, 28);
            border-radius: 18px;
        }
        QPushButton#segBtn {
            background: transparent;
            border: none;
            border-radius: 14px;
            padding: 6px 14px;
            color: #94a3b8;
            font-weight: 500;
        }
        QPushButton#segBtn:hover {
            background: rgba(255, 255, 255, 18);
            color: #f8fafc;
        }
        QPushButton#segBtn[active="true"] {
            background: rgba(255, 255, 255, 42);
            color: #ffffff;
            font-weight: 600;
            border: 1px solid rgba(255, 255, 255, 48);
        }
        QPushButton#navBtn {
            background: transparent;
            border: 1px solid transparent;
            border-radius: 12px;
            padding: 9px 12px;
            text-align: left;
            color: #94a3b8;
            font-weight: 500;
        }
        QPushButton#navBtn:hover {
            background: rgba(255, 255, 255, 18);
            color: #f8fafc;
        }
        QPushButton#navBtn[active="true"] {
            background: rgba(56, 189, 248, 36);
            border: 1px solid rgba(56, 189, 248, 65);
            color: #7dd3fc;
            font-weight: 600;
        }
        QPushButton {
            background: rgba(30, 41, 59, 195);
            border: 1px solid rgba(148, 163, 184, 55);
            border-radius: 14px;
            padding: 6px 14px;
            color: #e2e8f0;
            font-weight: 500;
        }
        QPushButton:hover {
            background: rgba(51, 65, 85, 220);
            border-color: rgba(148, 163, 184, 100);
        }
        QPushButton:disabled {
            color: #475569;
        }
        QPushButton#primary {
            background: qlineargradient(x1:0, y1:0, x2:0, y2:1,
                stop:0 #3b82f6, stop:1 #2563eb);
            border: 1px solid rgba(147, 197, 253, 120);
            color: #ffffff;
            font-weight: 600;
        }
        QPushButton#primary:hover {
            background: qlineargradient(x1:0, y1:0, x2:0, y2:1,
                stop:0 #2563eb, stop:1 #1d4ed8);
        }
        QPushButton#danger {
            background: rgba(244, 63, 94, 38);
            border: 1px solid rgba(244, 63, 94, 90);
            color: #fda4af;
            font-weight: 600;
        }
        QPushButton#winCtrl {
            background: transparent;
            border: none;
            border-radius: 8px;
            padding: 0px;
            color: #94a3b8;
        }
        QPushButton#winCtrl:hover { background: rgba(255, 255, 255, 25); color: #ffffff; }
        QPushButton#winClose {
            background: transparent;
            border: none;
            border-radius: 8px;
            padding: 0px;
            color: #94a3b8;
        }
        QPushButton#winClose:hover { background: #ef4444; color: #ffffff; }
        QLineEdit, QComboBox, QSpinBox {
            background: rgba(15, 23, 42, 210);
            border: 1px solid rgba(148, 163, 184, 60);
            border-radius: 10px;
            padding: 5px 10px;
            color: #f1f5f9;
        }
        QLineEdit:focus, QComboBox:focus, QSpinBox:focus {
            border: 1.5px solid #38bdf8;
        }
        QComboBox::drop-down { border: none; width: 22px; }
        QComboBox QAbstractItemView {
            background: #0f172a;
            border: 1px solid #334155;
            border-radius: 10px;
            selection-background-color: #1e3a8a;
            selection-color: #e0f2fe;
            color: #e2e8f0;
            padding: 4px;
            outline: 0;
        }
        QTableWidget, QListWidget {
            background: rgba(15, 23, 42, 145);
            alternate-background-color: rgba(30, 41, 59, 110);
            border: 1px solid rgba(255, 255, 255, 22);
            border-radius: 12px;
            gridline-color: transparent;
            selection-background-color: rgba(56, 189, 248, 48);
            selection-color: #ffffff;
            outline: 0;
        }
        QHeaderView::section {
            background: rgba(15, 23, 42, 210);
            border: none;
            border-bottom: 1px solid rgba(255, 255, 255, 25);
            padding: 7px 10px;
            font-weight: 600;
            color: #94a3b8;
        }
        QLabel#pageTitle { font-size: 17px; font-weight: 700; color: #f8fafc; }
        QLabel#muted { font-size: 12px; color: #94a3b8; }
        QLabel#statValue { font-size: 22px; font-weight: 700; color: #38bdf8; }
        QLabel#badgeGreen {
            background: rgba(16, 185, 129, 45);
            color: #6ee7b7;
            border-radius: 10px;
            padding: 2px 8px;
            font-size: 11px;
            font-weight: 600;
        }
        QLabel#versionBadge {
            background: rgba(30, 41, 59, 200);
            border: 1px solid rgba(255, 255, 255, 30);
            border-radius: 9px;
            padding: 1px 7px;
            font-size: 11px;
            font-family: Consolas, monospace;
            color: #94a3b8;
        }
        QFrame#consoleDrawer {
            background: rgba(8, 13, 25, 235);
            border: 1px solid rgba(255, 255, 255, 28);
            border-radius: 14px;
        }
        QPlainTextEdit#consoleLog, QPlainTextEdit#darkMono {
            background: rgba(5, 9, 18, 235);
            color: #cbd5e1;
            border: 1px solid rgba(255, 255, 255, 22);
            border-radius: 10px;
            font-family: Consolas, "JetBrains Mono", monospace;
            font-size: 12px;
            padding: 8px;
        }
        QFrame#dialogPanel {
            background: rgba(17, 25, 42, 245);
            border: 1px solid rgba(255, 255, 255, 38);
            border-radius: 18px;
        }
        QProgressBar {
            background: rgba(255, 255, 255, 25);
            border: none;
            border-radius: 4px;
            max-height: 6px;
        }
        QProgressBar::chunk {
            background: qlineargradient(x1:0, y1:0, x2:1, y2:0, stop:0 #38bdf8, stop:1 #3b82f6);
            border-radius: 4px;
        }
        QScrollArea { background: transparent; border: none; }
        QScrollArea > QWidget > QWidget { background: transparent; }
    """


# ---------------------------------------------------------------------------
# Frameless Liquid Glass Dialog Base
# ---------------------------------------------------------------------------
class StyledDialog(QDialog):
    def __init__(self, parent: QWidget | None, title: str, subtitle: str = "", min_w: int = 440):
        super().__init__(parent)
        self.setWindowFlags(Qt.FramelessWindowHint | Qt.Dialog)
        self.setAttribute(Qt.WA_TranslucentBackground, True)
        self._drag_pos: QPoint | None = None

        outer = QVBoxLayout(self)
        outer.setContentsMargins(14, 14, 14, 14)

        self.panel = QFrame(self)
        self.panel.setObjectName("dialogPanel")
        self.panel.setMinimumWidth(min_w)
        _add_soft_shadow(self.panel, blur=28, y_offset=8, alpha=55)
        outer.addWidget(self.panel)

        self.body_layout = QVBoxLayout(self.panel)
        self.body_layout.setContentsMargins(20, 16, 20, 18)
        self.body_layout.setSpacing(12)

        top = QHBoxLayout()
        title_col = QVBoxLayout()
        title_col.setSpacing(2)
        lbl = QLabel(title)
        lbl.setStyleSheet("font-size: 15px; font-weight: 700;")
        title_col.addWidget(lbl)
        if subtitle:
            sub = QLabel(subtitle)
            sub.setObjectName("muted")
            title_col.addWidget(sub)
        top.addLayout(title_col, 1)

        close_btn = QPushButton("×")
        close_btn.setObjectName("winClose")
        close_btn.setFixedSize(28, 28)
        close_btn.clicked.connect(self.reject)
        top.addWidget(close_btn, 0, Qt.AlignTop)
        self.body_layout.addLayout(top)

    def mousePressEvent(self, event) -> None:
        if event.button() == Qt.LeftButton:
            self._drag_pos = event.globalPosition().toPoint() - self.frameGeometry().topLeft()
        super().mousePressEvent(event)

    def mouseMoveEvent(self, event) -> None:
        if self._drag_pos is not None and event.buttons() & Qt.LeftButton:
            self.move(event.globalPosition().toPoint() - self._drag_pos)
        super().mouseMoveEvent(event)

    def mouseReleaseEvent(self, event) -> None:
        self._drag_pos = None
        super().mouseReleaseEvent(event)


# ---------------------------------------------------------------------------
# Dialogs: New Project, Partition Picker, Repack Params, Super Params
# ---------------------------------------------------------------------------
class NewProjectDialog(StyledDialog):
    def __init__(self, parent: QWidget | None):
        super().__init__(parent, "新建 ROM 工程", "建议使用英文与数字命名，避免第三方工具路径不兼容", 420)
        self.name_edit = QLineEdit()
        self.name_edit.setPlaceholderText("例如 DNA_MAYFLY_ORIGIN")
        self.body_layout.addWidget(QLabel("工程名称"))
        self.body_layout.addWidget(self.name_edit)

        btns = QHBoxLayout()
        btns.addStretch(1)
        cancel = QPushButton("取消")
        cancel.clicked.connect(self.reject)
        ok = QPushButton("创建工程")
        ok.setObjectName("primary")
        ok.clicked.connect(self.accept)
        btns.addWidget(cancel)
        btns.addWidget(ok)
        self.body_layout.addLayout(btns)
        self.name_edit.setFocus()

    def project_name(self) -> str:
        return self.name_edit.text().strip()


class RepackParamsDialog(StyledDialog):
    """Repack parameters dialog with custom MiB image size support."""

    def __init__(
        self,
        parent: QWidget | None,
        partitions: list[str],
        default_target: str = "IMG",
        default_sparse: bool = False,
    ):
        sub = f"已选 {len(partitions)} 个分区: {', '.join(partitions[:5])}" + (
            " ..." if len(partitions) > 5 else ""
        )
        super().__init__(parent, "回包参数配置", sub, 500)

        grid = QGridLayout()
        grid.setHorizontalSpacing(14)
        grid.setVerticalSpacing(10)

        self.target_combo = StyledComboBox()
        self.target_combo.addItems(["IMG", "DAT", "DAT.BR"])
        if default_target in ("IMG", "DAT", "DAT.BR"):
            self.target_combo.setCurrentText(default_target)

        self.fs_combo = StyledComboBox()
        self.fs_combo.addItems(["自动（按原始文件系统）", "EXT4", "EROFS"])

        self.size_mode = StyledComboBox()
        self.size_mode.addItems(["保留原始尺寸", "自动估算", "自定义 MiB"])

        self.custom_size_wrap = QWidget()
        cs_lay = QHBoxLayout(self.custom_size_wrap)
        cs_lay.setContentsMargins(0, 0, 0, 0)
        cs_lay.setSpacing(6)
        self.custom_size_input = QLineEdit("4096")
        self.custom_size_input.setPlaceholderText("输入数值")
        self.custom_size_unit = StyledComboBox()
        self.custom_size_unit.addItems(["MiB", "GiB"])
        self.custom_size_unit.setFixedWidth(74)
        cs_lay.addWidget(self.custom_size_input, 1)
        cs_lay.addWidget(self.custom_size_unit)
        self.custom_size_wrap.setVisible(False)
        self.size_mode.currentTextChanged.connect(
            lambda t: self.custom_size_wrap.setVisible(t == "自定义 MiB")
        )

        self.comp_combo = StyledComboBox()
        self.comp_combo.addItems(["lz4hc", "lz4", "zstd", "lzma"])

        self.level_spin = QSpinBox()
        self.level_spin.setRange(1, 12)
        self.level_spin.setValue(9)

        self.sparse_check = QCheckBox("输出 Android Sparse 镜像")
        self.sparse_check.setChecked(default_sparse)

        grid.addWidget(QLabel("输出格式"), 0, 0)
        grid.addWidget(self.target_combo, 1, 0)
        grid.addWidget(QLabel("目标文件系统"), 0, 1)
        grid.addWidget(self.fs_combo, 1, 1)

        grid.addWidget(QLabel("镜像大小策略"), 2, 0)
        grid.addWidget(self.size_mode, 3, 0)
        grid.addWidget(QLabel("自定义大小"), 2, 1)
        grid.addWidget(self.custom_size_wrap, 3, 1)

        grid.addWidget(QLabel("EROFS 压缩算法"), 4, 0)
        grid.addWidget(self.comp_combo, 5, 0)
        grid.addWidget(QLabel("EROFS 压缩等级 (1-12)"), 4, 1)
        grid.addWidget(self.level_spin, 5, 1)

        self.body_layout.addLayout(grid)
        self.body_layout.addWidget(self.sparse_check)

        btns = QHBoxLayout()
        btns.addStretch(1)
        cancel = QPushButton("取消")
        cancel.clicked.connect(self.reject)
        ok = QPushButton("确认开始回包")
        ok.setObjectName("primary")
        ok.clicked.connect(self._validate_and_accept)
        btns.addWidget(cancel)
        btns.addWidget(ok)
        self.body_layout.addLayout(btns)

    def _validate_and_accept(self) -> None:
        if self.size_mode.currentText() == "自定义 MiB":
            try:
                val = float(self.custom_size_input.text().strip())
                if val <= 0:
                    raise ValueError
            except ValueError:
                QMessageBox.warning(self, "参数错误", "请输入大于 0 的自定义镜像大小数值。")
                return
        self.accept()

    def options(self) -> dict:
        size_text = self.size_mode.currentText()
        if size_text == "保留原始尺寸":
            image_size = "original"
        elif size_text == "自动估算":
            image_size = "auto"
        else:
            raw_val = float(self.custom_size_input.text().strip())
            mib = raw_val * 1024.0 if self.custom_size_unit.currentText() == "GiB" else raw_val
            image_size = str(max(1, int(mib)))
        return {
            "target": {"IMG": "img", "DAT": "dat", "DAT.BR": "dat.br"}[self.target_combo.currentText()],
            "sparse": self.sparse_check.isChecked(),
            "filesystem": {
                "自动（按原始文件系统）": "auto",
                "EXT4": "ext",
                "EROFS": "erofs",
            }[self.fs_combo.currentText()],
            "image_size": image_size,
            "erofs_compressor": self.comp_combo.currentText(),
            "erofs_level": self.level_spin.value(),
        }


class SuperParamsDialog(StyledDialog):
    """Super synthesis dialog with dynamic group and custom SUPER_SIZE support."""

    def __init__(
        self,
        parent: QWidget | None,
        count: int,
        default_type: str = "Virtual A/B",
        default_sparse: bool = True,
        current_settings: dict | None = None,
    ):
        super().__init__(parent, "合成 Super 参数配置", f"已选 {count} 个镜像参与合成", 460)
        cfg = current_settings or {}

        form = QFormLayout()
        form.setSpacing(10)

        self.super_type = StyledComboBox()
        self.super_type.addItems(["A-only", "A/B", "Virtual A/B"])
        if default_type in ("A-only", "A/B", "Virtual A/B"):
            self.super_type.setCurrentText(default_type)

        self.group_combo = StyledComboBox()
        self.group_combo.addItems(["qti_dynamic_partitions", "google_dynamic_partitions"])
        cur_grp = str(cfg.get("GROUP_NAME", "qti_dynamic_partitions"))
        if cur_grp in ("qti_dynamic_partitions", "google_dynamic_partitions"):
            self.group_combo.setCurrentText(cur_grp)

        self.size_combo = StyledComboBox()
        self.size_combo.addItems(["保持当前设置", "9126805504 (8.5 GiB)", "12884901888 (12 GiB)", "自定义大小..."])

        self.custom_wrap = QWidget()
        cw = QHBoxLayout(self.custom_wrap)
        cw.setContentsMargins(0, 0, 0, 0)
        cw.setSpacing(6)
        self.custom_val = QLineEdit(str(cfg.get("SUPER_SIZE", "9126805504")))
        self.custom_unit = StyledComboBox()
        self.custom_unit.addItems(["Bytes", "MiB", "GiB"])
        self.custom_unit.setFixedWidth(80)
        cw.addWidget(self.custom_val, 1)
        cw.addWidget(self.custom_unit)
        self.custom_wrap.setVisible(False)
        self.size_combo.currentTextChanged.connect(
            lambda t: self.custom_wrap.setVisible(t == "自定义大小...")
        )

        self.sparse_check = QCheckBox("输出 Sparse 镜像")
        self.sparse_check.setChecked(default_sparse)

        form.addRow("分区方案", self.super_type)
        form.addRow("动态分区组名", self.group_combo)
        form.addRow("Super 总大小", self.size_combo)
        form.addRow("", self.custom_wrap)
        form.addRow("", self.sparse_check)
        self.body_layout.addLayout(form)

        btns = QHBoxLayout()
        btns.addStretch(1)
        cancel = QPushButton("取消")
        cancel.clicked.connect(self.reject)
        ok = QPushButton("确认合成 super.img")
        ok.setObjectName("primary")
        ok.clicked.connect(self._validate_and_accept)
        btns.addWidget(cancel)
        btns.addWidget(ok)
        self.body_layout.addLayout(btns)

    def _validate_and_accept(self) -> None:
        if self.size_combo.currentText() == "自定义大小...":
            try:
                val = float(self.custom_val.text().strip())
                if val <= 0:
                    raise ValueError
            except ValueError:
                QMessageBox.warning(self, "参数错误", "请输入有效的自定义 Super 大小。")
                return
        self.accept()

    def result_config(self) -> tuple[int, bool, dict]:
        stype = {"A-only": 0, "A/B": 1, "Virtual A/B": 2}[self.super_type.currentText()]
        updates: dict[str, str] = {"GROUP_NAME": self.group_combo.currentText()}
        sz_choice = self.size_combo.currentText()
        if sz_choice.startswith("9126805504"):
            updates["SUPER_SIZE"] = "9126805504"
        elif sz_choice.startswith("12884901888"):
            updates["SUPER_SIZE"] = "12884901888"
        elif sz_choice == "自定义大小...":
            val = float(self.custom_val.text().strip())
            unit = self.custom_unit.currentText()
            if unit == "GiB":
                byte_sz = int(val * 1024 * 1024 * 1024)
            elif unit == "MiB":
                byte_sz = int(val * 1024 * 1024)
            else:
                byte_sz = int(val)
            updates["SUPER_SIZE"] = str(max(1, byte_sz))
        return stype, self.sparse_check.isChecked(), updates


# ---------------------------------------------------------------------------
# Main Application Window (Liquid Glass Desktop Workbench)
# ---------------------------------------------------------------------------
class ArtWindow(QMainWindow):
    def __init__(self, root: Path | str | None = None):
        super().__init__()
        self.controller = ArtController(root or ROOT)
        self.ui_theme = self._load_theme()
        self.events: queue.Queue[dict] = queue.Queue()
        self.process: subprocess.Popen | None = None
        self._thread_busy = False
        self.inputs: dict[str, dict] = {}
        self.current_page = 0
        self.sidebar_collapsed = False
        self.console_expanded = False
        self._drag_pos: QPoint | None = None
        self._resize_edge: Qt.Edges | None = None
        self._resize_start_geom = None
        self._resize_start_pos = None
        self._edge_cursor_active = False

        self.setWindowTitle("Android ROM Toolkit")
        self.setWindowFlags(Qt.FramelessWindowHint | Qt.Window)
        self.resize(1280, 820)
        self.setMinimumSize(980, 660)

        self._build_ui()
        self._apply_theme()

        self.poll_timer = QTimer(self)
        self.poll_timer.setInterval(80)
        self.poll_timer.timeout.connect(self._poll)
        self.poll_timer.start()

        self.refresh_projects()
        self.refresh_runtime()
        self.refresh_plugins()
        self._switch_page(1)  # Default to Image Pipeline for fast daily workflow

        QApplication.instance().installEventFilter(self)

    # ---------------- Theme Persistence ----------------
    def _settings_path(self) -> Path:
        path = self.controller.root / "art-res" / "ui-settings.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        return path

    def _load_theme(self) -> str:
        try:
            data = json.loads(self._settings_path().read_text(encoding="utf-8"))
            theme = data.get("theme", "light")
            return theme if theme in ("light", "dark") else "light"
        except Exception:
            return "light"

    def _save_theme(self) -> None:
        try:
            self._settings_path().write_text(
                json.dumps({"theme": self.ui_theme}, indent=2, ensure_ascii=False),
                encoding="utf-8",
            )
        except Exception:
            pass

    def _toggle_theme(self) -> None:
        self.ui_theme = "dark" if self.ui_theme == "light" else "light"
        self._save_theme()
        self._apply_theme()

    def _apply_theme(self) -> None:
        self.setStyleSheet(build_qss(self.ui_theme))
        self.theme_btn.setText("日" if self.ui_theme == "dark" else "月")
        if hasattr(self, "theme_combo"):
            self.theme_combo.blockSignals(True)
            self.theme_combo.setCurrentText("深色" if self.ui_theme == "dark" else "浅色")
            self.theme_combo.blockSignals(False)
        _apply_win11_glass(self, self.ui_theme == "dark")

    # ---------------- UI Construction ----------------
    def _build_ui(self) -> None:
        shell = QWidget(self)
        shell.setObjectName("windowShell")
        self.setCentralWidget(shell)

        root_lay = QVBoxLayout(shell)
        root_lay.setContentsMargins(0, 0, 0, 0)
        root_lay.setSpacing(0)

        # 1. Unified Titlebar
        self.titlebar = QFrame()
        self.titlebar.setObjectName("titlebar")
        self.titlebar.setFixedHeight(52)
        tb = QHBoxLayout(self.titlebar)
        tb.setContentsMargins(14, 0, 10, 0)
        tb.setSpacing(10)

        self.btn_sidebar = QPushButton("☰")
        self.btn_sidebar.setFixedSize(32, 32)
        self.btn_sidebar.setToolTip("折叠/展开侧边栏")
        self.btn_sidebar.clicked.connect(self._toggle_sidebar)
        tb.addWidget(self.btn_sidebar)

        title_lbl = QLabel("Android ROM Toolkit")
        title_lbl.setStyleSheet("font-size: 14px; font-weight: 700;")
        ver_lbl = QLabel(f"v{APP_VERSION}")
        ver_lbl.setObjectName("versionBadge")
        tb.addWidget(title_lbl)
        tb.addWidget(ver_lbl)
        tb.addStretch(1)

        # Center Project Pill
        proj_pill = QFrame()
        proj_pill.setObjectName("glassPill")
        pp = QHBoxLayout(proj_pill)
        pp.setContentsMargins(10, 3, 6, 3)
        pp.setSpacing(6)
        p_lbl = QLabel("工程")
        p_lbl.setObjectName("muted")
        self.project_combo = StyledComboBox()
        self.project_combo.setMinimumWidth(180)
        self.project_combo.currentTextChanged.connect(self._on_project_changed)
        btn_quick_new = QPushButton("+")
        btn_quick_new.setObjectName("primary")
        btn_quick_new.setFixedSize(26, 26)
        btn_quick_new.setStyleSheet("padding: 0px; font-size: 16px; font-weight: 600;")
        btn_quick_new.setToolTip("新建工程")
        btn_quick_new.clicked.connect(self._open_new_project_dialog)
        pp.addWidget(p_lbl)
        pp.addWidget(self.project_combo)
        pp.addWidget(btn_quick_new)
        tb.addWidget(proj_pill)
        tb.addStretch(1)

        # Right Status Pill, Theme Toggle, Window Controls
        self.status_pill = QPushButton("● 就绪")
        self.status_pill.setToolTip("点击展开/收起任务日志终端")
        self.status_pill.clicked.connect(lambda: self._set_console_expanded(not self.console_expanded))
        tb.addWidget(self.status_pill)

        self.theme_btn = QPushButton("月")
        self.theme_btn.setFixedSize(32, 32)
        self.theme_btn.setStyleSheet("padding: 0px; font-size: 14px;")
        self.theme_btn.setToolTip("切换浅色/深色液态玻璃主题")
        self.theme_btn.clicked.connect(self._toggle_theme)
        tb.addWidget(self.theme_btn)

        for sym, obj, slot in (
            ("—", "winCtrl", self.showMinimized),
            ("□", "winCtrl", self._toggle_maximize),
            ("×", "winClose", self.close),
        ):
            b = QPushButton(sym)
            b.setObjectName(obj)
            b.setFixedSize(36, 30)
            b.clicked.connect(slot)
            tb.addWidget(b)

        root_lay.addWidget(self.titlebar)

        # 2. Main Body (Floating Sidebar + Right Workspace & Console Dock)
        body = QHBoxLayout()
        body.setContentsMargins(12, 12, 12, 12)
        body.setSpacing(12)
        root_lay.addLayout(body, 1)

        # Floating Glass Sidebar
        self.sidebar = QFrame()
        self.sidebar.setObjectName("sidebar")
        self.sidebar.setFixedWidth(196)
        sb = QVBoxLayout(self.sidebar)
        sb.setContentsMargins(10, 12, 10, 12)
        sb.setSpacing(6)

        self.nav_buttons: list[tuple[QPushButton, str, str]] = []
        nav_items = [
            ("⊞", "工作台"),
            ("图", "镜像处理"),
            ("⚙", "工具链与参数"),
            ("🛡", "高级工具"),
            ("⚡", "MCP 连接"),
        ]
        for idx, (icon_txt, label_txt) in enumerate(nav_items):
            btn = QPushButton(f"{icon_txt}   {label_txt}")
            btn.setObjectName("navBtn")
            btn.setCursor(Qt.PointingHandCursor)
            btn.clicked.connect(lambda _=False, i=idx: self._switch_page(i))
            sb.addWidget(btn)
            self.nav_buttons.append((btn, icon_txt, label_txt))

        sb.addStretch(1)

        # Sidebar Footer (Fixed collapse alignment — zero overflow)
        self.sidebar_footer = QFrame()
        sf = QVBoxLayout(self.sidebar_footer)
        sf.setContentsMargins(4, 8, 4, 0)
        sf.setSpacing(4)
        self.backend_row = QHBoxLayout()
        self.backend_row.setContentsMargins(0, 0, 0, 0)
        self.lbl_backend_title = QLabel("运行后端")
        self.lbl_backend_title.setObjectName("muted")
        self.sidebar_backend_badge = QLabel("Native")
        self.sidebar_backend_badge.setObjectName("badgeGreen")
        self.sidebar_backend_badge.setAlignment(Qt.AlignCenter)
        self.backend_row.addWidget(self.lbl_backend_title)
        self.backend_row.addStretch(1)
        self.backend_row.addWidget(self.sidebar_backend_badge)
        sf.addLayout(self.backend_row)

        self.lbl_platform_note = QLabel("Windows · GUI / CLI / MCP")
        self.lbl_platform_note.setObjectName("muted")
        self.lbl_platform_note.setStyleSheet("font-size: 11px;")
        sf.addWidget(self.lbl_platform_note)
        sb.addWidget(self.sidebar_footer)

        body.addWidget(self.sidebar)

        # Right Column: Page Stack + Collapsible Console Drawer
        right_col = QVBoxLayout()
        right_col.setSpacing(10)
        body.addLayout(right_col, 1)

        self.pages = QStackedWidget()
        self.pages.addWidget(self._build_workspace_page())
        self.pages.addWidget(self._build_images_page())
        self.pages.addWidget(self._build_runtime_page())
        self.pages.addWidget(self._build_advanced_page())
        self.pages.addWidget(self._build_mcp_page())
        right_col.addWidget(self.pages, 1)

        # 3. Global Collapsible Bottom Console Drawer
        self.console_drawer = QFrame()
        self.console_drawer.setObjectName("consoleDrawer")
        self.console_drawer.setFixedHeight(40)
        cd = QVBoxLayout(self.console_drawer)
        cd.setContentsMargins(12, 6, 10, 6)
        cd.setSpacing(6)

        ch = QHBoxLayout()
        ch.setSpacing(8)
        self.console_title = QLabel(">_  任务日志终端")
        self.console_title.setStyleSheet("font-weight: 600; color: #f1f5f9;")
        self.status = QLabel("就绪")
        self.status.setStyleSheet("color: #94a3b8; font-size: 12px;")
        self.progress = QProgressBar()
        self.progress.setRange(0, 0)
        self.progress.setFixedWidth(120)
        self.progress.setVisible(False)

        self.cancel_btn = QPushButton("取消任务")
        self.cancel_btn.setObjectName("danger")
        self.cancel_btn.setFixedHeight(26)
        self.cancel_btn.setEnabled(False)
        self.cancel_btn.clicked.connect(self._cancel_job)

        clear_btn = QPushButton("清空")
        clear_btn.setFixedHeight(26)
        clear_btn.clicked.connect(lambda: self.log.clear())

        self.console_toggle_btn = QPushButton("展开")
        self.console_toggle_btn.setFixedSize(52, 26)
        self.console_toggle_btn.setStyleSheet("padding: 0px; font-size: 12px;")
        self.console_toggle_btn.clicked.connect(
            lambda: self._set_console_expanded(not self.console_expanded)
        )

        ch.addWidget(self.console_title)
        ch.addWidget(self.status)
        ch.addWidget(self.progress)
        ch.addStretch(1)
        ch.addWidget(self.cancel_btn)
        ch.addWidget(clear_btn)
        ch.addWidget(self.console_toggle_btn)
        cd.addLayout(ch)

        self.log = QPlainTextEdit()
        self.log.setObjectName("consoleLog")
        self.log.setReadOnly(True)
        self.log.setMaximumBlockCount(20000)
        self.log.setVisible(False)
        cd.addWidget(self.log, 1)

        right_col.addWidget(self.console_drawer)

    # ---------------- Helper Widgets ----------------
    def _make_table(self, headers: list[str], multi: bool = True) -> QTableWidget:
        t = QTableWidget(0, len(headers))
        t.setHorizontalHeaderLabels(headers)
        t.setSelectionBehavior(QAbstractItemView.SelectRows)
        t.setSelectionMode(
            QAbstractItemView.ExtendedSelection if multi else QAbstractItemView.SingleSelection
        )
        t.setEditTriggers(QAbstractItemView.NoEditTriggers)
        t.setAlternatingRowColors(True)
        t.setShowGrid(False)
        t.verticalHeader().setVisible(False)
        t.horizontalHeader().setSectionResizeMode(QHeaderView.Stretch)
        return t

    def _make_segmented_bar(self, labels: list[str], callback) -> tuple[QFrame, list[QPushButton]]:
        bar = QFrame()
        bar.setObjectName("segBar")
        lay = QHBoxLayout(bar)
        lay.setContentsMargins(4, 4, 4, 4)
        lay.setSpacing(4)
        btns: list[QPushButton] = []
        for idx, text in enumerate(labels):
            b = QPushButton(text)
            b.setObjectName("segBtn")
            b.setCursor(Qt.PointingHandCursor)
            b.clicked.connect(lambda _=False, i=idx: callback(i))
            lay.addWidget(b)
            btns.append(b)
        return bar, btns

    def _set_seg_active(self, btns: list[QPushButton], active_idx: int) -> None:
        for i, b in enumerate(btns):
            b.setProperty("active", i == active_idx)
            b.style().unpolish(b)
            b.style().polish(b)

    # ---------------- Page 1: Workspace ----------------
    def _build_workspace_page(self) -> QWidget:
        page = QWidget()
        lay = QVBoxLayout(page)
        lay.setContentsMargins(0, 0, 0, 0)
        lay.setSpacing(12)

        top = QHBoxLayout()
        title_box = QVBoxLayout()
        t = QLabel("ROM 工程工作台")
        t.setObjectName("pageTitle")
        s = QLabel("管理工程目录（INPUT / WORKSPACE / OUT），双击工程可直接进入镜像处理")
        s.setObjectName("muted")
        title_box.addWidget(t)
        title_box.addWidget(s)
        top.addLayout(title_box, 1)

        self.proj_search = QLineEdit()
        self.proj_search.setPlaceholderText("搜索工程...")
        self.proj_search.setFixedWidth(200)
        self.proj_search.textChanged.connect(self._filter_projects)
        btn_new = QPushButton("+ 新建工程")
        btn_new.setObjectName("primary")
        btn_new.clicked.connect(self._open_new_project_dialog)
        top.addWidget(self.proj_search)
        top.addWidget(btn_new)
        lay.addLayout(top)

        # Stats Row
        stats = QHBoxLayout()
        stats.setSpacing(12)
        self.stat_projects = self._stat_card("工程总数", "0")
        self.stat_inputs = self._stat_card("输入文件总数", "0")
        self.stat_outputs = self._stat_card("已生成产物", "0")
        for card in (self.stat_projects, self.stat_inputs, self.stat_outputs):
            stats.addWidget(card, 1)
        lay.addLayout(stats)

        # Project List Panel
        panel = QFrame()
        panel.setObjectName("glassPanel")
        pl = QVBoxLayout(panel)
        pl.setContentsMargins(14, 14, 14, 14)
        pl.setSpacing(10)

        self.project_table = self._make_table(["工程名称", "状态", "输入文件", "输出产物"], multi=False)
        self.project_table.itemDoubleClicked.connect(self._open_selected_project)
        pl.addWidget(self.project_table, 1)

        actions = QHBoxLayout()
        b_enter = QPushButton("进入处理")
        b_enter.setObjectName("primary")
        b_enter.clicked.connect(self._open_selected_project)
        b_ref = QPushButton("刷新")
        b_ref.clicked.connect(self.refresh_projects)
        b_open = QPushButton("打开工程目录")
        b_open.clicked.connect(self._open_project_dir)
        b_del = QPushButton("删除工程")
        b_del.setObjectName("danger")
        b_del.clicked.connect(self._delete_project)
        actions.addWidget(b_enter)
        actions.addWidget(b_ref)
        actions.addWidget(b_open)
        actions.addStretch(1)
        actions.addWidget(b_del)
        pl.addLayout(actions)
        lay.addWidget(panel, 1)

        tip = QLabel("提示：请勿删除「工程目录/configs」文件夹（打包所需分区上下文均在此处）；若第三方工具不兼容中文路径，建议使用英文与数字命名工程。")
        tip.setObjectName("muted")
        tip.setWordWrap(True)
        lay.addWidget(tip)
        return page

    def _stat_card(self, label: str, value: str) -> QFrame:
        f = QFrame()
        f.setObjectName("glassPanel")
        fl = QVBoxLayout(f)
        fl.setContentsMargins(16, 12, 16, 12)
        fl.setSpacing(2)
        l1 = QLabel(label)
        l1.setObjectName("muted")
        l2 = QLabel(value)
        l2.setObjectName("statValue")
        fl.addWidget(l1)
        fl.addWidget(l2)
        f._val_label = l2  # type: ignore[attr-defined]
        return f

    # ---------------- Page 2: Image Pipeline (3-Step Segmented Flow) ----------------
    def _build_images_page(self) -> QWidget:
        page = QWidget()
        lay = QVBoxLayout(page)
        lay.setContentsMargins(0, 0, 0, 0)
        lay.setSpacing(10)

        top = QHBoxLayout()
        seg_bar, self.img_seg_btns = self._make_segmented_bar(
            ["1  输入文件 (INPUT)", "2  工作区分区 (WORKSPACE)", "3  合成 Super (OUT)"],
            self._switch_img_tab,
        )
        top.addWidget(seg_bar)
        top.addStretch(1)

        b_imp = QPushButton("导入文件")
        b_imp.setObjectName("primary")
        b_imp.clicked.connect(self._import_files)
        b_rom = QPushButton("导入 ROM ZIP")
        b_rom.clicked.connect(self._import_rom_zip)
        b_ref = QPushButton("刷新")
        b_ref.clicked.connect(self.refresh_inputs)
        b_out = QPushButton("打开输出")
        b_out.clicked.connect(self._open_out_dir)
        for b in (b_imp, b_rom, b_ref, b_out):
            top.addWidget(b)
        lay.addLayout(top)

        self.img_stack = QStackedWidget()
        lay.addWidget(self.img_stack, 1)

        # Sub-view 0: Input Files
        v_in = QFrame()
        v_in.setObjectName("glassPanel")
        vil = QVBoxLayout(v_in)
        vil.setContentsMargins(14, 12, 14, 12)
        vil.setSpacing(10)

        in_bar = QHBoxLayout()
        self.btn_sel_all_in = QPushButton("全选")
        self.btn_sel_all_in.clicked.connect(lambda: self.input_table.selectAll())
        self.lbl_in_count = QLabel("已选 0 项")
        self.lbl_in_count.setObjectName("muted")
        self.batch_type = StyledComboBox()
        self.batch_type.addItems(
            ["IMG / Sparse / Boot", "Payload.bin", "new.dat", "new.dat.br", "WIN 分片", "super.img"]
        )
        b_batch = QPushButton("按类型提取")
        b_batch.clicked.connect(self._extract_by_type)
        in_bar.addWidget(self.btn_sel_all_in)
        in_bar.addWidget(self.lbl_in_count)
        in_bar.addStretch(1)
        in_bar.addWidget(QLabel("批量:"))
        in_bar.addWidget(self.batch_type)
        in_bar.addWidget(b_batch)
        vil.addLayout(in_bar)

        self.input_table = self._make_table(["文件（格式）", "大小"])
        self.input_table.itemSelectionChanged.connect(
            lambda: self.lbl_in_count.setText(
                f"已选 {len(self.input_table.selectionModel().selectedRows())} 项"
            )
        )
        vil.addWidget(self.input_table, 1)

        in_foot = QHBoxLayout()
        self.deep = QCheckBox("Payload / super 继续解包内部 IMG")
        self.deep.setChecked(True)
        b_sp = QPushButton("转为 Sparse")
        b_sp.clicked.connect(lambda: self._convert("sparse"))
        b_rw = QPushButton("转为 RAW")
        b_rw.clicked.connect(lambda: self._convert("raw"))
        b_ext = QPushButton("提取所选")
        b_ext.setObjectName("primary")
        b_ext.clicked.connect(self._extract)
        in_foot.addWidget(self.deep)
        in_foot.addStretch(1)
        in_foot.addWidget(b_sp)
        in_foot.addWidget(b_rw)
        in_foot.addWidget(b_ext)
        vil.addLayout(in_foot)
        self.img_stack.addWidget(v_in)

        # Sub-view 1: Workspace Partitions
        v_ws = QFrame()
        v_ws.setObjectName("glassPanel")
        vwl = QVBoxLayout(v_ws)
        vwl.setContentsMargins(14, 12, 14, 12)
        vwl.setSpacing(10)

        ws_bar = QHBoxLayout()
        b_all_p = QPushButton("全选")
        b_all_p.clicked.connect(lambda: self.partition_table.selectAll())
        self.lbl_part_count = QLabel("已选 0 项")
        self.lbl_part_count.setObjectName("muted")
        b_open_ws = QPushButton("打开工作区目录")
        b_open_ws.clicked.connect(self._open_workspace_dir)
        ws_bar.addWidget(b_all_p)
        ws_bar.addWidget(self.lbl_part_count)
        ws_bar.addStretch(1)
        ws_bar.addWidget(b_open_ws)
        vwl.addLayout(ws_bar)

        self.partition_table = self._make_table(["分区", "原文件系统"])
        self.partition_table.itemSelectionChanged.connect(
            lambda: self.lbl_part_count.setText(
                f"已选 {len(self.partition_table.selectionModel().selectedRows())} 项"
            )
        )
        vwl.addWidget(self.partition_table, 1)

        ws_foot = QHBoxLayout()
        self.repack_target = StyledComboBox()
        self.repack_target.addItems(["IMG", "DAT", "DAT.BR"])
        self.repack_sparse = QCheckBox("默认输出 Sparse")
        b_rep = QPushButton("配置参数并回包所选分区")
        b_rep.setObjectName("primary")
        b_rep.clicked.connect(self._repack)
        ws_foot.addWidget(QLabel("默认格式:"))
        ws_foot.addWidget(self.repack_target)
        ws_foot.addWidget(self.repack_sparse)
        ws_foot.addStretch(1)
        ws_foot.addWidget(b_rep)
        vwl.addLayout(ws_foot)
        self.img_stack.addWidget(v_ws)

        # Sub-view 2: Synthesize Super
        v_sup = QFrame()
        v_sup.setObjectName("glassPanel")
        vsl = QVBoxLayout(v_sup)
        vsl.setContentsMargins(14, 12, 14, 12)
        vsl.setSpacing(10)

        sup_bar = QHBoxLayout()
        b_all_s = QPushButton("全选")
        b_all_s.clicked.connect(lambda: self.super_table.selectAll())
        self.lbl_sup_count = QLabel("已选 0 项")
        self.lbl_sup_count.setObjectName("muted")
        sup_bar.addWidget(b_all_s)
        sup_bar.addWidget(self.lbl_sup_count)
        sup_bar.addStretch(1)
        vsl.addLayout(sup_bar)

        self.super_table = self._make_table(["镜像（格式）", "来源", "大小"])
        self.super_table.itemSelectionChanged.connect(
            lambda: self.lbl_sup_count.setText(
                f"已选 {len(self.super_table.selectionModel().selectedRows())} 项"
            )
        )
        vsl.addWidget(self.super_table, 1)

        sup_foot = QHBoxLayout()
        self.super_type = StyledComboBox()
        self.super_type.addItems(["A-only", "A/B", "Virtual A/B"])
        self.super_type.setCurrentText("Virtual A/B")
        self.super_sparse = QCheckBox("Sparse 输出")
        self.super_sparse.setChecked(True)
        b_sup = QPushButton("配置参数并合成 super.img")
        b_sup.setObjectName("primary")
        b_sup.clicked.connect(self._repack_super)
        sup_foot.addWidget(QLabel("方案:"))
        sup_foot.addWidget(self.super_type)
        sup_foot.addWidget(self.super_sparse)
        sup_foot.addStretch(1)
        sup_foot.addWidget(b_sup)
        vsl.addLayout(sup_foot)
        self.img_stack.addWidget(v_sup)

        self._switch_img_tab(0)
        return page

    # ---------------- Page 3: Toolchain & CLI Settings ----------------
    def _build_runtime_page(self) -> QWidget:
        page = QWidget()
        lay = QVBoxLayout(page)
        lay.setContentsMargins(0, 0, 0, 0)
        lay.setSpacing(10)

        top = QHBoxLayout()
        t = QLabel("工具链与回包参数")
        t.setObjectName("pageTitle")
        top.addWidget(t)
        top.addStretch(1)
        seg_bar, self.tc_seg_btns = self._make_segmented_bar(
            ["环境与后端", "CLI 高级参数"], self._switch_tc_tab
        )
        top.addWidget(seg_bar)
        lay.addLayout(top)

        self.tc_stack = QStackedWidget()
        lay.addWidget(self.tc_stack, 1)

        # Tab 0: Backend & Capabilities
        v_be = QWidget()
        vbl = QVBoxLayout(v_be)
        vbl.setContentsMargins(0, 0, 0, 0)
        vbl.setSpacing(10)

        be_card = QFrame()
        be_card.setObjectName("glassPanel")
        bc = QGridLayout(be_card)
        bc.setContentsMargins(16, 14, 16, 14)
        bc.setSpacing(10)

        self.theme_combo = StyledComboBox()
        self.theme_combo.addItems(["浅色", "深色"])
        self.theme_combo.currentTextChanged.connect(self._on_theme_combo)

        self.backend = StyledComboBox()
        self.backend.addItems(["native", "wsl"])

        self.tool_dir = QLineEdit()
        self.tool_dir.setPlaceholderText("自定义 Windows 工具目录（可选）")
        b_browse = QPushButton("浏览")
        b_browse.clicked.connect(self._browse_tools_dir)
        b_save_be = QPushButton("保存配置")
        b_save_be.setObjectName("primary")
        b_save_be.clicked.connect(self._save_backend)
        b_boot = QPushButton("自动补齐 Windows 工具")
        b_boot.clicked.connect(self._bootstrap_tools)
        self.backend_label = QLabel("检测中...")
        self.backend_label.setObjectName("muted")

        bc.addWidget(QLabel("界面主题"), 0, 0)
        bc.addWidget(self.theme_combo, 0, 1)
        bc.addWidget(QLabel("运行后端"), 0, 2)
        bc.addWidget(self.backend, 0, 3)

        bc.addWidget(QLabel("工具目录"), 1, 0)
        bc.addWidget(self.tool_dir, 1, 1, 1, 2)
        row_btns = QHBoxLayout()
        row_btns.addWidget(b_browse)
        row_btns.addWidget(b_save_be)
        bc.addLayout(row_btns, 1, 3)

        bc.addWidget(self.backend_label, 2, 0, 1, 3)
        bc.addWidget(b_boot, 2, 3)
        vbl.addWidget(be_card)

        cap_card = QFrame()
        cap_card.setObjectName("glassPanel")
        cl = QVBoxLayout(cap_card)
        cl.setContentsMargins(14, 12, 14, 12)
        self.capability_table = self._make_table(["功能", "状态", "工具"], multi=False)
        cl.addWidget(self.capability_table, 1)
        vbl.addWidget(cap_card, 1)
        self.tc_stack.addWidget(v_be)

        # Tab 1: CLI Advanced Settings (13 keys)
        v_cli = QFrame()
        v_cli.setObjectName("glassPanel")
        vcl = QVBoxLayout(v_cli)
        vcl.setContentsMargins(16, 14, 16, 14)
        vcl.setSpacing(10)

        scroll = QScrollArea()
        scroll.setWidgetResizable(True)
        inner = QWidget()
        grid = QGridLayout(inner)
        grid.setHorizontalSpacing(18)
        grid.setVerticalSpacing(10)

        self.cli_combos: dict[str, StyledComboBox] = {}
        cli_specs = [
            ("REPACK_EROFS_IMG", "镜像文件系统", ["EXT4", "EROFS"]),
            ("REPACK_SPARSE_IMG", "默认输出稀疏", ["RAW", "Sparse"]),
            ("REPACK_TO_RW", "镜像读写权限", ["RO", "RW"]),
            ("RESIZE_IMG", "EXT4 压缩空间", ["True", "False"]),
            ("RESIZE_EROFSIMG", "EROFS 压缩算法", ["无", "lz4hc", "lz4"]),
            ("EROFS_LEVEL", "EROFS 压缩等级", [str(i) for i in range(1, 13)]),
            ("EROFS_OLD_KERNEL", "旧内核 EROFS 兼容", ["False", "True"]),
            ("REPACK_BR_LEVEL", "Brotli 压缩等级", [str(i) for i in range(0, 10)]),
            ("UNPACK_SPLIT_DAT", "DAT 分段数", ["5", "10", "15", "20", "30"]),
            ("SUPER_SIZE", "Super 总大小", ["AUTO", "9126805504", "12884901888"]),
            ("GROUP_NAME", "动态分区组名", ["qti_dynamic_partitions", "google_dynamic_partitions"]),
            ("UTC", "打包时间戳", ["LIVE", "0"]),
            ("BOOT_SKIP_RAMDISK", "Boot 跳过 Ramdisk", ["False", "True"]),
        ]
        for i, (key, title, opts) in enumerate(cli_specs):
            r, c = divmod(i, 2)
            box = QHBoxLayout()
            lbl = QLabel(f"{title} ({key})")
            lbl.setMinimumWidth(210)
            cb = StyledComboBox()
            cb.setEditable(key == "SUPER_SIZE")
            cb.addItems(opts)
            self.cli_combos[key] = cb
            box.addWidget(lbl)
            box.addWidget(cb, 1)
            grid.addLayout(box, r, c)

        scroll.setWidget(inner)
        vcl.addWidget(scroll, 1)

        cli_foot = QHBoxLayout()
        cli_foot.addStretch(1)
        b_save_cli = QPushButton("保存 CLI 设置")
        b_save_cli.setObjectName("primary")
        b_save_cli.clicked.connect(self._save_cli_settings)
        cli_foot.addWidget(b_save_cli)
        vcl.addLayout(cli_foot)
        self.tc_stack.addWidget(v_cli)

        self._switch_tc_tab(0)
        return page

    # ---------------- Page 4: Advanced (AVB / OTA / Plugins) ----------------
    def _build_advanced_page(self) -> QWidget:
        page = QWidget()
        lay = QVBoxLayout(page)
        lay.setContentsMargins(0, 0, 0, 0)
        lay.setSpacing(10)

        top = QHBoxLayout()
        t = QLabel("高级工具")
        t.setObjectName("pageTitle")
        top.addWidget(t)
        top.addStretch(1)
        seg_bar, self.adv_seg_btns = self._make_segmented_bar(
            ["AVB / VBMeta", "OTA 工作区", "插件管理"], self._switch_adv_tab
        )
        top.addWidget(seg_bar)
        lay.addLayout(top)

        self.adv_stack = QStackedWidget()
        lay.addWidget(self.adv_stack, 1)

        # Sub 0: AVB
        v_avb = QWidget()
        al = QHBoxLayout(v_avb)
        al.setContentsMargins(0, 0, 0, 0)
        al.setSpacing(12)

        avb_left = QFrame()
        avb_left.setObjectName("glassPanel")
        avl = QVBoxLayout(avb_left)
        avl.setContentsMargins(16, 14, 16, 14)
        avl.setSpacing(10)

        p_row = QHBoxLayout()
        self.avb_path = QLineEdit()
        self.avb_path.setPlaceholderText("选择镜像文件（如 vbmeta.img / boot.img）")
        b_avb_br = QPushButton("浏览")
        b_avb_br.clicked.connect(self._browse_avb_image)
        p_row.addWidget(self.avb_path, 1)
        p_row.addWidget(b_avb_br)
        avl.addWidget(QLabel("目标镜像路径"))
        avl.addLayout(p_row)

        act_row = QHBoxLayout()
        b_info = QPushButton("解析信息")
        b_info.clicked.connect(lambda: self._avb_call("info"))
        b_ver = QPushButton("验证签名")
        b_ver.clicked.connect(lambda: self._avb_call("verify"))
        b_era = QPushButton("去除签名")
        b_era.setObjectName("danger")
        b_era.clicked.connect(lambda: self._avb_call("erase"))
        for b in (b_info, b_ver, b_era):
            act_row.addWidget(b)
        avl.addLayout(act_row)

        self.avb_kind = StyledComboBox()
        self.avb_kind.addItems(["Hash footer", "Hashtree footer"])
        self.avb_key_mode = StyledComboBox()
        self.avb_key_mode.addItems(
            ["无密钥（不签名）", "内置 RSA2048 测试密钥", "内置 RSA4096 测试密钥", "自定义密钥"]
        )
        self.avb_key_mode.setCurrentText("内置 RSA4096 测试密钥")
        self.avb_key_path = QLineEdit()
        self.avb_key_path.setPlaceholderText("自定义 PEM 密钥路径")
        b_key = QPushButton("选择密钥")
        b_key.clicked.connect(self._browse_avb_key)
        k_row = QHBoxLayout()
        k_row.addWidget(self.avb_key_path, 1)
        k_row.addWidget(b_key)

        b_add = QPushButton("添加 / 重签 Footer")
        b_add.setObjectName("primary")
        b_add.clicked.connect(self._avb_add_footer)

        avl.addWidget(QLabel("Footer 类型"))
        avl.addWidget(self.avb_kind)
        avl.addWidget(QLabel("签名密钥"))
        avl.addWidget(self.avb_key_mode)
        avl.addLayout(k_row)
        avl.addWidget(b_add)
        avl.addStretch(1)

        self.avb_output = QPlainTextEdit()
        self.avb_output.setObjectName("darkMono")
        self.avb_output.setReadOnly(True)
        self.avb_output.setMaximumBlockCount(3000)
        self.avb_output.setPlaceholderText("AVB 解析与签名结果将显示在此处...")

        al.addWidget(avb_left, 5)
        al.addWidget(self.avb_output, 6)
        self.adv_stack.addWidget(v_avb)

        # Sub 1: OTA Workspace
        v_ota = QFrame()
        v_ota.setObjectName("glassPanel")
        ol = QVBoxLayout(v_ota)
        ol.setContentsMargins(16, 14, 16, 14)
        ol.setSpacing(10)

        r1 = QHBoxLayout()
        self.ota_zip_combo = StyledComboBox()
        self.ota_zip_combo.currentTextChanged.connect(self._ota_select_zip)
        b_ota_ref = QPushButton("刷新状态")
        b_ota_ref.clicked.connect(self._refresh_ota)
        b_ota_dir = QPushButton("打开 OTA_WORK")
        b_ota_dir.clicked.connect(self._open_ota_dir)
        r1.addWidget(QLabel("目标 OTA:"))
        r1.addWidget(self.ota_zip_combo, 1)
        r1.addWidget(b_ota_ref)
        r1.addWidget(b_ota_dir)
        ol.addLayout(r1)

        r2 = QHBoxLayout()
        b_imp_ota = QPushButton("导入 OTA ZIP")
        b_imp_ota.clicked.connect(self._ota_import_zip)
        b_imp_img = QPushButton("导入替换镜像")
        b_imp_img.clicked.connect(self._ota_import_images)
        self.ota_disable_avb = QCheckBox("禁用 AVB 修补")
        b_gen_k = QPushButton("生成密钥")
        b_gen_k.clicked.connect(self._ota_generate_keys)
        b_patch = QPushButton("修补 OTA")
        b_patch.setObjectName("primary")
        b_patch.clicked.connect(self._ota_patch)
        b_verify = QPushButton("验证 OTA")
        b_verify.setObjectName("primary")
        b_verify.clicked.connect(self._ota_verify)
        for w in (b_imp_ota, b_imp_img, self.ota_disable_avb, b_gen_k, b_patch, b_verify):
            r2.addWidget(w)
        ol.addLayout(r2)

        r3 = QHBoxLayout()
        self.ota_super_parts = QLineEdit()
        self.ota_super_parts.setPlaceholderText("可选：新增 super 动态分区名（逗号分隔）")
        self.ota_key_label = QLabel("密钥状态：未知")
        self.ota_key_label.setObjectName("muted")
        r3.addWidget(self.ota_super_parts, 1)
        r3.addWidget(self.ota_key_label)
        ol.addLayout(r3)

        self.ota_files = QPlainTextEdit()
        self.ota_files.setObjectName("darkMono")
        self.ota_files.setReadOnly(True)
        ol.addWidget(self.ota_files, 1)
        self.adv_stack.addWidget(v_ota)

        # Sub 2: Plugins
        v_plg = QFrame()
        v_plg.setObjectName("glassPanel")
        plg = QVBoxLayout(v_plg)
        plg.setContentsMargins(16, 14, 16, 14)
        plg.setSpacing(10)

        self.plugin_list = QListWidget()
        plg.addWidget(self.plugin_list, 1)

        pr = QHBoxLayout()
        b_pr = QPushButton("刷新插件")
        b_pr.clicked.connect(self.refresh_plugins)
        b_pi = QPushButton("安装插件 ZIP")
        b_pi.setObjectName("primary")
        b_pi.clicked.connect(self._install_plugin)
        b_pd = QPushButton("删除选中插件")
        b_pd.setObjectName("danger")
        b_pd.clicked.connect(self._remove_plugin)
        pr.addWidget(b_pr)
        pr.addWidget(b_pi)
        pr.addStretch(1)
        pr.addWidget(b_pd)
        plg.addLayout(pr)
        self.adv_stack.addWidget(v_plg)

        self._switch_adv_tab(0)
        return page

    # ---------------- Page 5: MCP Connection ----------------
    def _build_mcp_page(self) -> QWidget:
        page = QWidget()
        lay = QVBoxLayout(page)
        lay.setContentsMargins(0, 0, 0, 0)
        lay.setSpacing(10)

        t = QLabel("MCP 连接配置")
        t.setObjectName("pageTitle")
        s = QLabel("让支持 MCP 的 AI 客户端调用同一套工程与镜像操作")
        s.setObjectName("muted")
        lay.addWidget(t)
        lay.addWidget(s)

        card = QFrame()
        card.setObjectName("glassPanel")
        cl = QVBoxLayout(card)
        cl.setContentsMargins(16, 14, 16, 14)
        cl.setSpacing(10)

        if getattr(sys, "frozen", False):
            cfg = {"mcpServers": {"android-rom-toolkit": {"command": sys.executable, "args": ["--mcp"]}}}
        else:
            cfg = {
                "mcpServers": {
                    "android-rom-toolkit": {
                        "command": sys.executable,
                        "args": [str(self.controller.root / "Scripts" / "main.py"), "--mcp"],
                    }
                }
            }
        self.mcp_text = QPlainTextEdit(json.dumps(cfg, indent=2, ensure_ascii=False))
        self.mcp_text.setObjectName("darkMono")
        self.mcp_text.setReadOnly(True)
        cl.addWidget(self.mcp_text, 1)

        row = QHBoxLayout()
        b_copy = QPushButton("复制连接配置")
        b_copy.setObjectName("primary")
        b_copy.clicked.connect(
            lambda: (
                QApplication.clipboard().setText(self.mcp_text.toPlainText()),
                self.status.setText("已复制 MCP 配置"),
            )
        )
        row.addWidget(b_copy)
        row.addStretch(1)
        cl.addLayout(row)
        lay.addWidget(card, 1)
        return page

    # ---------------- Navigation & Layout Controls ----------------
    def _switch_page(self, idx: int) -> None:
        self.current_page = idx
        self.pages.setCurrentIndex(idx)
        for i, (btn, _ic, _lb) in enumerate(self.nav_buttons):
            btn.setProperty("active", i == idx)
            btn.style().unpolish(btn)
            btn.style().polish(btn)
        if idx == 1:
            self.refresh_inputs()
        elif idx == 3:
            self._refresh_ota()

    def _switch_img_tab(self, idx: int) -> None:
        self.img_stack.setCurrentIndex(idx)
        self._set_seg_active(self.img_seg_btns, idx)

    def _switch_tc_tab(self, idx: int) -> None:
        self.tc_stack.setCurrentIndex(idx)
        self._set_seg_active(self.tc_seg_btns, idx)

    def _switch_adv_tab(self, idx: int) -> None:
        self.adv_stack.setCurrentIndex(idx)
        self._set_seg_active(self.adv_seg_btns, idx)

    def _toggle_sidebar(self) -> None:
        self.sidebar_collapsed = not self.sidebar_collapsed
        self.sidebar.setFixedWidth(64 if self.sidebar_collapsed else 196)
        self.lbl_backend_title.setVisible(not self.sidebar_collapsed)
        self.lbl_platform_note.setVisible(not self.sidebar_collapsed)
        if self.sidebar_collapsed:
            self.sidebar_backend_badge.setStyleSheet(
                "padding: 2px 4px; font-size: 10px; border-radius: 8px;"
            )
            self.sidebar_footer.layout().setContentsMargins(0, 8, 0, 0)
        else:
            self.sidebar_backend_badge.setStyleSheet("")
            self.sidebar_footer.layout().setContentsMargins(4, 8, 4, 0)

        for btn, ic, lb in self.nav_buttons:
            if self.sidebar_collapsed:
                btn.setText(ic)
                btn.setToolTip(lb)
                btn.setStyleSheet("text-align: center; padding: 9px 0px;")
            else:
                btn.setText(f"{ic}   {lb}")
                btn.setToolTip("")
                btn.setStyleSheet("")

    def _set_console_expanded(self, expanded: bool) -> None:
        self.console_expanded = expanded
        self.log.setVisible(expanded)
        self.console_drawer.setFixedHeight(220 if expanded else 40)
        self.console_toggle_btn.setText("收起" if expanded else "展开")

    def _toggle_maximize(self) -> None:
        if self.isMaximized():
            self.showNormal()
        else:
            self.showMaximized()

    # ---------------- Data Refresh ----------------
    def _require_project(self) -> str | None:
        proj = self.project_combo.currentText().strip()
        if not proj:
            QMessageBox.information(self, "提示", "请先创建或选择一个工程。")
            return None
        return proj

    def _on_project_changed(self, _name: str) -> None:
        if self.current_page == 1:
            self.refresh_inputs()
        elif self.current_page == 3:
            self._refresh_ota()

    def refresh_projects(self) -> None:
        current = self.project_combo.currentText()
        projects = self.controller.list_projects()
        self.project_combo.blockSignals(True)
        self.project_combo.clear()
        for p in projects:
            self.project_combo.addItem(p["name"])
        if current and self.project_combo.findText(current) >= 0:
            self.project_combo.setCurrentText(current)
        self.project_combo.blockSignals(False)

        self.stat_projects._val_label.setText(str(len(projects)))  # type: ignore[attr-defined]
        self.stat_inputs._val_label.setText(str(sum(int(p.get("input_count", 0)) for p in projects)))  # type: ignore[attr-defined]
        self.stat_outputs._val_label.setText(str(sum(int(p.get("output_count", 0)) for p in projects)))  # type: ignore[attr-defined]

        self.project_table.setRowCount(0)
        for p in projects:
            r = self.project_table.rowCount()
            self.project_table.insertRow(r)
            self.project_table.setItem(r, 0, QTableWidgetItem(str(p.get("name", ""))))
            self.project_table.setItem(r, 1, QTableWidgetItem(state_text(p.get("state"))))
            self.project_table.setItem(r, 2, QTableWidgetItem(str(p.get("input_count", 0))))
            self.project_table.setItem(r, 3, QTableWidgetItem(str(p.get("output_count", 0))))
        self._filter_projects(self.proj_search.text())
        if self.current_page == 1:
            self.refresh_inputs()

    def _filter_projects(self, text: str) -> None:
        q = text.strip().lower()
        for r in range(self.project_table.rowCount()):
            item = self.project_table.item(r, 0)
            self.project_table.setRowHidden(r, bool(q) and (not item or q not in item.text().lower()))

    def refresh_inputs(self) -> None:
        proj = self.project_combo.currentText().strip()
        self.inputs.clear()
        self.input_table.setRowCount(0)
        self.partition_table.setRowCount(0)
        self.super_table.setRowCount(0)
        if not proj:
            return

        in_items = self.controller.list_inputs(proj)
        for idx, item in enumerate(in_items):
            self.inputs[str(idx)] = item
            r = self.input_table.rowCount()
            self.input_table.insertRow(r)
            name = str(item["name"])
            fmt = str(item.get("format", "")).lower()
            label = image_label(name, fmt) if name.lower().endswith(".img") else name
            self.input_table.setItem(r, 0, QTableWidgetItem(label))
            self.input_table.setItem(r, 1, QTableWidgetItem(_fmt_size(item.get("size"))))

        parts = self.controller.list_partitions(proj)
        for item in parts:
            r = self.partition_table.rowCount()
            self.partition_table.insertRow(r)
            self.partition_table.setItem(r, 0, QTableWidgetItem(str(item.get("name", ""))))
            self.partition_table.setItem(r, 1, QTableWidgetItem(str(item.get("format", ""))))

        outputs = self.controller.list_outputs(proj)
        super_rows: list[tuple[str, str, str, object]] = []
        for item in in_items:
            if str(item.get("name", "")).lower().endswith(".img"):
                super_rows.append((item["name"], "INPUT", str(item.get("format", "")).upper(), item.get("size")))
        for item in outputs:
            if str(item.get("name", "")).lower().endswith(".img"):
                fmt = _image_format(item.get("path", ""))
                super_rows.append((item["name"], "OUT", fmt, item.get("size")))

        for name, src, fmt, sz in super_rows:
            r = self.super_table.rowCount()
            self.super_table.insertRow(r)
            cell = QTableWidgetItem(image_label(name, fmt))
            cell.setData(Qt.UserRole, name)
            self.super_table.setItem(r, 0, cell)
            self.super_table.setItem(r, 1, QTableWidgetItem(src))
            self.super_table.setItem(r, 2, QTableWidgetItem(_fmt_size(sz)))

        self.img_seg_btns[0].setText(f"1  输入文件 ({len(in_items)})")
        self.img_seg_btns[1].setText(f"2  工作区分区 ({len(parts)})")
        self.img_seg_btns[2].setText(f"3  合成 Super ({len(super_rows)})")

    def refresh_runtime(self) -> None:
        st = self.controller.toolchain_status()
        mode = str(st.get("mode", "native"))
        self.backend.setCurrentText(mode if mode in ("native", "wsl") else "native")
        self.sidebar_backend_badge.setText("Native" if mode == "native" else "WSL")
        self.backend_label.setText(str(st.get("label", mode)))

        caps = st.get("capabilities", {}) or {}
        self.capability_table.setRowCount(0)
        for name, info in caps.items():
            r = self.capability_table.rowCount()
            self.capability_table.insertRow(r)
            ok = bool(info.get("available")) if isinstance(info, dict) else bool(info)
            tools = ", ".join(info.get("tools", [])) if isinstance(info, dict) else ""
            self.capability_table.setItem(r, 0, QTableWidgetItem(str(name)))
            self.capability_table.setItem(r, 1, QTableWidgetItem("可用" if ok else "缺失"))
            self.capability_table.setItem(r, 2, QTableWidgetItem(tools))

        cfg = self.controller.get_settings() or {}
        for key, cb in self.cli_combos.items():
            if key in cfg:
                val = str(cfg[key])
                if cb.findText(val) >= 0:
                    cb.setCurrentText(val)
                elif cb.isEditable():
                    cb.setCurrentText(val)

    def refresh_plugins(self) -> None:
        self.plugin_list.clear()
        for item in self.controller.list_plugins():
            self.plugin_list.addItem(str(item.get("name", "")))

    # ---------------- Project Actions ----------------
    def _open_new_project_dialog(self) -> None:
        dlg = NewProjectDialog(self)
        if dlg.exec() == QDialog.Accepted and dlg.project_name():
            self.controller.create_project(dlg.project_name())
            self.refresh_projects()
            self.project_combo.setCurrentText(dlg.project_name())
            self._switch_page(1)

    def _open_selected_project(self) -> None:
        rows = self.project_table.selectionModel().selectedRows()
        if rows:
            name = self.project_table.item(rows[0].row(), 0).text()
            self.project_combo.setCurrentText(name)
            self._switch_page(1)

    def _open_project_dir(self) -> None:
        proj = self._require_project()
        if proj:
            QDesktopServices.openUrl(QUrl.fromLocalFile(str(self.controller.root / proj)))

    def _open_out_dir(self) -> None:
        proj = self._require_project()
        if proj:
            QDesktopServices.openUrl(QUrl.fromLocalFile(str(self.controller.root / proj / "OUT")))

    def _open_workspace_dir(self) -> None:
        proj = self._require_project()
        if proj:
            QDesktopServices.openUrl(QUrl.fromLocalFile(str(self.controller.root / proj / "WORKSPACE")))

    def _delete_project(self) -> None:
        proj = self._require_project()
        if not proj:
            return
        if QMessageBox.question(self, "确认删除", f"确定删除工程 {proj} 吗？") == QMessageBox.Yes:
            self.controller.delete_project(proj)
            self.refresh_projects()

    # ---------------- Image Pipeline Actions ----------------
    def _selected_inputs(self) -> list[str]:
        return [
            self.inputs[str(i.row())]["path"]
            for i in self.input_table.selectionModel().selectedRows()
            if str(i.row()) in self.inputs
        ]

    def _import_files(self) -> None:
        proj = self._require_project()
        if not proj:
            return
        paths, _ = QFileDialog.getOpenFileNames(self, "选择要导入的镜像或文件")
        if paths:
            self._thread_call(lambda: self.controller.import_inputs(proj, paths), "正在导入文件...")

    def _import_rom_zip(self) -> None:
        proj = self._require_project()
        if not proj:
            return
        path, _ = QFileDialog.getOpenFileName(self, "选择 ROM ZIP 包", "", "ZIP Files (*.zip);;All Files (*)")
        if path:
            self._thread_call(lambda: self.controller.import_rom_archive(proj, path), "正在导入 ROM ZIP...")

    def _choose_partitions(self, title: str, names: list[str]) -> list[str] | None:
        dlg = StyledDialog(self, title, f"共检测到 {len(names)} 个分区", 420)
        lst = QListWidget()
        for n in names:
            it = QListWidgetItem(n)
            it.setCheckState(Qt.Checked)
            lst.addItem(it)
        dlg.body_layout.addWidget(lst)

        row = QHBoxLayout()
        b_all = QPushButton("全选")
        b_all.clicked.connect(
            lambda: [lst.item(i).setCheckState(Qt.Checked) for i in range(lst.count())]
        )
        b_none = QPushButton("全不选")
        b_none.clicked.connect(
            lambda: [lst.item(i).setCheckState(Qt.Unchecked) for i in range(lst.count())]
        )
        ok = QPushButton("开始提取")
        ok.setObjectName("primary")
        ok.clicked.connect(dlg.accept)
        row.addWidget(b_all)
        row.addWidget(b_none)
        row.addStretch(1)
        row.addWidget(ok)
        dlg.body_layout.addLayout(row)

        if dlg.exec() != QDialog.Accepted:
            return None
        return [lst.item(i).text() for i in range(lst.count()) if lst.item(i).checkState() == Qt.Checked]

    def _extract(self) -> None:
        proj = self._require_project()
        paths = self._selected_inputs()
        if not proj or not paths:
            return
        params: dict = {"project": proj, "sources": paths, "deep": self.deep.isChecked()}
        if len(paths) == 1:
            row_idx = str(self.input_table.selectionModel().selectedRows()[0].row())
            fmt = str(self.inputs.get(row_idx, {}).get("format", "")).lower()
            if fmt == "payload":
                parts = [p["name"] if isinstance(p, dict) else str(p) for p in self.controller.payload_partitions(proj, paths[0])]
                chosen = self._choose_partitions("选择 Payload 分区", parts)
                if not chosen:
                    return
                params["payload_partitions"] = chosen
            elif fmt == "super":
                parts = self.controller.super_partitions(proj, paths[0])
                chosen = self._choose_partitions("选择 super 逻辑分区", parts)
                if not chosen:
                    return
                params["super_partitions"] = chosen
        self._start("extract", **params)

    def _extract_by_type(self) -> None:
        proj = self._require_project()
        if not proj:
            return
        mapping = {
            "IMG / Sparse / Boot": {"img", "sparse", "boot", "erofs", "ext4", "raw"},
            "Payload.bin": {"payload"},
            "new.dat": {"dat"},
            "new.dat.br": {"dat.br", "br"},
            "WIN 分片": {"win"},
            "super.img": {"super"},
        }
        wanted = mapping.get(self.batch_type.currentText(), set())
        matches = [v for v in self.inputs.values() if str(v.get("format", "")).lower() in wanted]
        if not matches:
            QMessageBox.information(self, "提示", "当前工程中没有匹配该类型的输入文件。")
            return
        self._start("extract", project=proj, sources=[m["path"] for m in matches], deep=self.deep.isChecked())

    def _convert(self, target: str) -> None:
        proj = self._require_project()
        paths = self._selected_inputs()
        if not proj or not paths:
            return
        self._start("convert", project=proj, source=paths[0], target=target)

    def _repack(self) -> None:
        proj = self._require_project()
        if not proj:
            return
        selection = [
            self.partition_table.item(i.row(), 0).text()
            for i in self.partition_table.selectionModel().selectedRows()
        ]
        if not selection:
            QMessageBox.information(self, "提示", "请先选择要回包的工作区分区。")
            return
        dlg = RepackParamsDialog(
            self,
            selection,
            default_target=self.repack_target.currentText(),
            default_sparse=self.repack_sparse.isChecked(),
        )
        if dlg.exec() != QDialog.Accepted:
            return
        opts = dlg.options()
        if len(selection) == 1:
            self._start("repack", project=proj, partition=selection[0], **opts)
        else:
            self._start("repack_batch", project=proj, partitions=selection, **opts)

    def _repack_super(self) -> None:
        proj = self._require_project()
        if not proj:
            return
        rows = self.super_table.selectionModel().selectedRows()
        if not rows:
            QMessageBox.information(self, "提示", "请先选择参与合成的镜像。")
            return
        sources: list[str] = []
        for idx in rows:
            cell = self.super_table.item(idx.row(), 0)
            name = cell.data(Qt.UserRole) or cell.text()
            src_dir = self.super_table.item(idx.row(), 1).text()
            sources.append(str(self.controller.root / proj / src_dir / name))

        dlg = SuperParamsDialog(
            self,
            len(sources),
            default_type=self.super_type.currentText(),
            default_sparse=self.super_sparse.isChecked(),
            current_settings=self.controller.get_settings(),
        )
        if dlg.exec() != QDialog.Accepted:
            return
        stype, sparse, updates = dlg.result_config()
        if updates:
            self.controller.update_settings(updates)
        self._start("repack_super", project=proj, sources=sources, super_type=stype, sparse=sparse)

    # ---------------- Runtime & Settings Actions ----------------
    def _on_theme_combo(self, text: str) -> None:
        target = "dark" if text == "深色" else "light"
        if target != self.ui_theme:
            self.ui_theme = target
            self._save_theme()
            self._apply_theme()

    def _browse_tools_dir(self) -> None:
        d = QFileDialog.getExistingDirectory(self, "选择工具目录")
        if d:
            self.tool_dir.setText(d)

    def _save_backend(self) -> None:
        self.controller.configure_tools(self.tool_dir.text().strip(), self.backend.currentText())
        self.refresh_runtime()
        self.status.setText("工具链配置已保存")

    def _bootstrap_tools(self) -> None:
        self._thread_call(lambda: self.controller.bootstrap_tools(), "正在自动补齐 Windows 工具...")

    def _save_cli_settings(self) -> None:
        updates = {k: cb.currentText() for k, cb in self.cli_combos.items()}
        self.controller.update_settings(updates)
        self.status.setText("CLI 高级参数已保存")

    # ---------------- Advanced: AVB / OTA / Plugins ----------------
    def _browse_avb_image(self) -> None:
        p, _ = QFileDialog.getOpenFileName(self, "选择镜像文件")
        if p:
            self.avb_path.setText(p)

    def _browse_avb_key(self) -> None:
        p, _ = QFileDialog.getOpenFileName(self, "选择 RSA PEM 密钥", "", "PEM Keys (*.pem);;All Files (*)")
        if p:
            self.avb_key_path.setText(p)

    def _avb_call(self, op: str) -> None:
        path = self.avb_path.text().strip()
        if not path:
            return
        fn_map = {
            "info": lambda: self.controller.avb_info(path),
            "verify": lambda: self.controller.avb_verify(path),
            "erase": lambda: self.controller.avb_erase_footer(path),
        }
        self._thread_call(fn_map[op], f"正在执行 AVB {op}...")

    def _avb_add_footer(self) -> None:
        path = self.avb_path.text().strip()
        if not path:
            return
        kind = "hashtree" if "Hashtree" in self.avb_kind.currentText() else "hash"
        km = self.avb_key_mode.currentText()
        key = None
        if "RSA2048" in km:
            key = "builtin:rsa2048"
        elif "RSA4096" in km:
            key = "builtin:rsa4096"
        elif "自定义" in km:
            key = self.avb_key_path.text().strip() or None
        self._thread_call(
            lambda: self.controller.avb_add_footer(path, kind=kind, key=key),
            "正在添加 AVB Footer...",
        )

    def _refresh_ota(self) -> None:
        proj = self.project_combo.currentText().strip()
        if not proj:
            return
        st = self.controller.ota_status(proj)
        self.ota_zip_combo.blockSignals(True)
        self.ota_zip_combo.clear()
        for z in st.get("stock_zips", []):
            self.ota_zip_combo.addItem(str(z))
        if st.get("selected"):
            self.ota_zip_combo.setCurrentText(str(st["selected"]))
        self.ota_zip_combo.blockSignals(False)
        self.ota_key_label.setText(f"密钥状态：{'已就绪' if st.get('keys') else '未生成'}")
        lines = [
            f"Stock ZIPs : {', '.join(st.get('stock_zips', [])) or '无'}",
            f"Input IMGs : {', '.join(st.get('input_images', [])) or '无'}",
            f"Signed ZIPs: {', '.join(st.get('signed_zips', [])) or '无'}",
        ]
        self.ota_files.setPlainText("\n".join(lines))

    def _open_ota_dir(self) -> None:
        proj = self._require_project()
        if proj:
            QDesktopServices.openUrl(QUrl.fromLocalFile(str(self.controller.root / proj / "OTA_WORK")))

    def _ota_select_zip(self, name: str) -> None:
        proj = self.project_combo.currentText().strip()
        if proj and name:
            self._thread_call(lambda: self.controller.ota_select_zip(proj, name), "切换目标 OTA...")

    def _ota_import_zip(self) -> None:
        proj = self._require_project()
        if not proj:
            return
        src, _ = QFileDialog.getOpenFileName(self, "导入 OTA ZIP", "", "ZIP Files (*.zip)")
        if not src:
            return
        layout = self.controller._layout(proj)
        dst_dir = Path(layout["ota_stock"]) if isinstance(layout, dict) and "ota_stock" in layout else (self.controller.root / proj / "OTA_WORK" / "stock-zip")
        dst_dir.mkdir(parents=True, exist_ok=True)
        target = dst_dir / Path(src).name
        shutil.copy2(src, target)
        self.controller.ota_select_zip(proj, target.name)
        self._refresh_ota()

    def _ota_import_images(self) -> None:
        proj = self._require_project()
        if not proj:
            return
        files, _ = QFileDialog.getOpenFileNames(self, "导入替换镜像", "", "IMG Files (*.img);;All Files (*)")
        if not files:
            return
        layout = self.controller._layout(proj)
        dst_dir = Path(layout["ota_input"]) if isinstance(layout, dict) and "ota_input" in layout else (self.controller.root / proj / "OTA_WORK" / "input-img")
        dst_dir.mkdir(parents=True, exist_ok=True)
        for f in files:
            shutil.copy2(f, dst_dir / Path(f).name)
        self._refresh_ota()

    def _ota_generate_keys(self) -> None:
        proj = self._require_project()
        if proj:
            self._thread_call(lambda: self.controller.ota_generate_keys(proj), "正在生成 OTA 签名密钥...")

    def _ota_patch(self) -> None:
        proj = self._require_project()
        if not proj:
            return
        names = [x.strip() for x in self.ota_super_parts.text().split(",") if x.strip()] or None
        self._thread_call(
            lambda: self.controller.ota_patch(
                proj, disable_avb=self.ota_disable_avb.isChecked(), super_partitions=names
            ),
            "正在修补 OTA...",
        )

    def _ota_verify(self) -> None:
        proj = self._require_project()
        if proj:
            self._thread_call(lambda: self.controller.ota_verify(proj), "正在验证 OTA 签名...")

    def _install_plugin(self) -> None:
        path, _ = QFileDialog.getOpenFileName(self, "选择插件 ZIP", "", "ZIP Files (*.zip)")
        if path:
            self._thread_call(lambda: self.controller.install_plugin(path), "正在安装插件...")

    def _remove_plugin(self) -> None:
        item = self.plugin_list.currentItem()
        if item:
            self._thread_call(lambda: self.controller.remove_plugin(item.text()), "正在移除插件...")

    # ---------------- Background Jobs & Event Stream ----------------
    def _busy(self, running: bool, label: str = "就绪") -> None:
        self.progress.setVisible(running)
        self.cancel_btn.setEnabled(running and self.process is not None)
        self.status.setText(label)
        self.status_pill.setText("● 任务运行中" if running else "● 就绪")

    def _log(self, msg: str) -> None:
        if msg:
            self.log.appendPlainText(msg)

    def _start(self, operation: str, **params) -> None:
        if self.process is not None or self._thread_busy:
            QMessageBox.information(self, "任务运行中", "请等待当前任务完成或先取消任务。")
            return
        self._set_console_expanded(True)
        self._log(f">>> 开始任务: {operation}")
        self.process = self.controller.start_job(self.controller.job_request(operation, **params))
        self._busy(True, f"运行中: {operation}...")

        def read() -> None:
            proc = self.process
            if proc is None or proc.stdout is None:
                self.events.put({"event": "finished", "code": -1})
                return
            for line in proc.stdout:
                text = line.strip()
                if not text:
                    continue
                try:
                    self.events.put(json.loads(text))
                except ValueError:
                    self.events.put({"event": "log", "message": text})
            proc.wait()
            self.events.put({"event": "finished", "code": proc.returncode})

        threading.Thread(target=read, daemon=True).start()

    def _thread_call(self, fn, message: str) -> None:
        if self.process is not None or self._thread_busy:
            QMessageBox.information(self, "任务运行中", "请等待当前任务完成。")
            return
        self._thread_busy = True
        self._set_console_expanded(True)
        self._busy(True, message)
        self._log(f">>> {message}")

        def run() -> None:
            try:
                res = fn()
                self.events.put({"event": "result", "data": {"outputs": res}})
            except Exception as exc:
                self.events.put({"event": "error", "message": str(exc)})
            finally:
                self.events.put({"event": "finished", "code": 0})

        threading.Thread(target=run, daemon=True).start()

    def _cancel_job(self) -> None:
        if self.process is not None:
            try:
                self.process.terminate()
                self._log("[已取消] 用户终止了当前任务")
            except Exception:
                pass

    def _poll(self) -> None:
        for _ in range(120):
            try:
                event = self.events.get_nowait()
            except queue.Empty:
                break
            kind = event.get("event")
            if kind == "log":
                self._log(str(event.get("message", "")))
            elif kind == "progress":
                self.status.setText(str(event.get("message", "任务运行中...")))
            elif kind == "error":
                self._log("失败：" + str(event.get("message", "")))
                self.status.setText("任务失败 · 详情见日志")
            elif kind == "result":
                data = event.get("data", {}) or {}
                outputs = data.get("outputs", [])
                if isinstance(outputs, dict) and ("output" in outputs or "operation" in outputs):
                    self.avb_output.setPlainText(
                        str(outputs.get("output") or json.dumps(outputs, indent=2, ensure_ascii=False))
                    )
                if isinstance(outputs, (list, tuple)):
                    for o in outputs:
                        self._log(f"[结果] {o}")
                    count = len(outputs)
                elif isinstance(outputs, dict):
                    self._log(json.dumps(outputs, indent=2, ensure_ascii=False))
                    count = len(outputs)
                else:
                    self._log(f"[结果] {outputs}")
                    count = 1 if outputs else 0
                self.status.setText(f"任务完成 · {count} 个结果")
            elif kind == "toolchain":
                for dl in (event.get("data", {}) or {}).get("downloaded", []):
                    self._log(f"[已下载工具] {dl}")
                self.refresh_runtime()
            elif kind == "finished":
                self.process = None
                self._thread_busy = False
                self._busy(False, self.status.text() if "失败" in self.status.text() else "就绪")
                self.refresh_projects()
                self.refresh_plugins()
                if self.current_page == 3:
                    self._refresh_ota()

    # ---------------- Frameless Drag & 7px Edge Resize ----------------
    def _edge_at(self, global_pos: QPoint) -> Qt.Edges:
        margin = 7
        rect = self.frameGeometry()
        edge = Qt.Edges()
        if global_pos.x() <= rect.left() + margin:
            edge |= Qt.LeftEdge
        elif global_pos.x() >= rect.right() - margin:
            edge |= Qt.RightEdge
        if global_pos.y() <= rect.top() + margin:
            edge |= Qt.TopEdge
        elif global_pos.y() >= rect.bottom() - margin:
            edge |= Qt.BottomEdge
        return edge

    def _set_edge_cursor(self, edge: Qt.Edges) -> None:
        left = bool(edge & Qt.LeftEdge)
        right = bool(edge & Qt.RightEdge)
        top = bool(edge & Qt.TopEdge)
        bottom = bool(edge & Qt.BottomEdge)
        if (left and top) or (right and bottom):
            shape = Qt.SizeFDiagCursor
        elif (right and top) or (left and bottom):
            shape = Qt.SizeBDiagCursor
        elif left or right:
            shape = Qt.SizeHorCursor
        else:
            shape = Qt.SizeVerCursor
        self.setCursor(shape)
        self._edge_cursor_active = True

    def _resize_to(self, global_pos: QPoint) -> None:
        if self._resize_edge is None or self._resize_start_geom is None:
            return
        delta = global_pos - self._resize_start_pos
        geo = QRect(self._resize_start_geom)
        min_w = max(self.minimumWidth(), 1)
        min_h = max(self.minimumHeight(), 1)
        if self._resize_edge & Qt.LeftEdge:
            geo.setLeft(min(geo.left() + delta.x(), geo.right() - min_w + 1))
        elif self._resize_edge & Qt.RightEdge:
            geo.setRight(max(geo.right() + delta.x(), geo.left() + min_w - 1))
        if self._resize_edge & Qt.TopEdge:
            geo.setTop(min(geo.top() + delta.y(), geo.bottom() - min_h + 1))
        elif self._resize_edge & Qt.BottomEdge:
            geo.setBottom(max(geo.bottom() + delta.y(), geo.top() + min_h - 1))
        self.setGeometry(geo)

    def eventFilter(self, obj: QObject, event: QEvent) -> bool:
        kind = event.type()
        if kind in (QEvent.MouseMove, QEvent.MouseButtonPress, QEvent.MouseButtonRelease):
            pos = event.globalPosition().toPoint()
            if kind == QEvent.MouseMove and not event.buttons():
                if not self.isMaximized():
                    edge = self._edge_at(pos)
                    if edge:
                        self._set_edge_cursor(edge)
                    elif self._edge_cursor_active:
                        self.unsetCursor()
                        self._edge_cursor_active = False
            elif kind == QEvent.MouseButtonPress and event.button() == Qt.LeftButton:
                edge = self._edge_at(pos) if not self.isMaximized() else Qt.Edges()
                if edge:
                    self._resize_edge = edge
                    self._resize_start_geom = self.geometry()
                    self._resize_start_pos = pos
                    self._set_edge_cursor(edge)
                    return True
            elif kind == QEvent.MouseMove and self._resize_edge is not None and event.buttons() & Qt.LeftButton:
                self._resize_to(pos)
                return True
            elif kind == QEvent.MouseButtonRelease and self._resize_edge is not None:
                self._resize_edge = None
                self._resize_start_geom = None
                self._resize_start_pos = None
                self.unsetCursor()
                self._edge_cursor_active = False
                return True

        if obj is self.titlebar:
            if kind == QEvent.MouseButtonDblClick:
                self._toggle_maximize()
                return True
            if kind == QEvent.MouseButtonPress and event.button() == Qt.LeftButton:
                self._drag_pos = event.globalPosition().toPoint() - self.frameGeometry().topLeft()
                return False
            if kind == QEvent.MouseMove and self._drag_pos is not None and event.buttons() & Qt.LeftButton:
                if self.isMaximized():
                    self.showNormal()
                self.move(event.globalPosition().toPoint() - self._drag_pos)
                return True
            if kind == QEvent.MouseButtonRelease:
                self._drag_pos = None
        return super().eventFilter(obj, event)


def launch(root=None) -> int:
    app = QApplication.instance() or QApplication(sys.argv)
    app.setStyle("Fusion")
    app.setFont(QFont("Microsoft YaHei UI", 10))
    win = ArtWindow(root)
    win.show()
    return app.exec()


if __name__ == "__main__":
    raise SystemExit(launch())