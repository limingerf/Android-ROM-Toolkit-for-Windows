"""Qt desktop interface for Android ROM Toolkit.

The workbench uses Qt's native window/backing-store pipeline and keeps the
controller and worker protocol in one desktop frontend.
"""
from __future__ import annotations

import json
import os
import queue
import re
import subprocess
import sys
import threading
from pathlib import Path

from PySide6.QtCore import QObject, Qt, QTimer, Signal, QEvent, QPoint
from PySide6.QtGui import QAction, QIcon, QFont, QPixmap, QDesktopServices, QRegion, QPainterPath, QPalette, QColor
from PySide6.QtWidgets import (
    QApplication, QCheckBox, QComboBox, QDialog, QDialogButtonBox, QFileDialog,
    QFormLayout, QFrame, QGridLayout, QGroupBox, QHBoxLayout, QLabel, QLineEdit,
    QListWidget, QListWidgetItem, QMainWindow, QMessageBox, QPlainTextEdit,
    QProgressBar, QPushButton, QSpinBox, QSplitter, QStackedWidget, QTableWidget,
    QTableWidgetItem, QTabWidget, QVBoxLayout, QWidget, QHeaderView,
    QScrollArea, QSizePolicy, QAbstractItemView, QStyledItemDelegate,
)
from PySide6.QtCore import QUrl, QRectF

from Scripts.application import ArtController, ROOT
from Scripts.Platform.runtime import CAPABILITIES, process_options
from Scripts.version import APP_VERSION

ANSI = re.compile(r"\x1b\[[0-?]*[ -/]*[@-~]")
FORMAT_NAMES = {"ext": "EXT4", "erofs": "EROFS", "sparse": "Sparse", "boot": "Boot",
                "vendor_boot": "Vendor boot", "payload": "Payload", "super": "Super",
                "dat": "DAT", "dat.br": "DAT.BR", "win": "WIN", "zip": "ROM ZIP",
                "unknown": "未识别"}
STATE_NAMES = {"new": "可用", "incomplete": "未初始化", "unsupported": "旧版布局",
               "invalid": "无效", "empty": "空工程"}


def size_text(size):
    value = float(size)
    for unit in ("B", "KiB", "MiB", "GiB", "TiB"):
        if value < 1024 or unit == "TiB":
            return f"{value:.1f} {unit}"
        value /= 1024


def format_text(fmt):
    """Return the user-facing format label for an inspected input."""
    return FORMAT_NAMES.get(fmt, fmt or "未识别")


def image_label(name, fmt):
    """Show an image name together with its format, e.g. ``vendor.img（EXT4）``."""
    return f"{name}（{format_text(fmt)}）"


class StyledComboBox(QComboBox):
    """Use item-view painting so popup rows follow the application's theme."""

    def __init__(self, parent=None):
        super().__init__(parent)
        # Fusion's default combo menu delegate paints rows using menu palette
        # roles and bypasses item selectors in the workbench stylesheet.
        view = self.view()
        self.setItemDelegate(QStyledItemDelegate(view))

    def showPopup(self):
        view = self.view()
        view.ensurePolished()
        # Include the stylesheet's row padding and popup frame; otherwise a
        # short combo such as the theme selector elides even two characters.
        view.setMinimumWidth(max(self.width(), view.sizeHintForColumn(0)
                                 + 2 * view.frameWidth() + 8))
        super().showPopup()


class EventBridge(QObject):
    event = Signal(dict)


class TitleBar(QFrame):
    """Compact title bar drawn by Qt instead of the Windows frame.

    The application still uses a regular top-level window and the parent
    installs an application event filter for edge resizing.  Keeping the title
    bar as a normal widget means it is rendered by the same backing store as
    the rest of the page, so there is no second native frame to flash while
    the window is resized.
    """

    def __init__(self, window):
        super().__init__(window)
        self.window = window
        self.setObjectName("titlebar")
        self.setFixedHeight(48)
        self._drag_offset = None
        layout = QHBoxLayout(self)
        layout.setContentsMargins(16, 0, 8, 0)
        layout.setSpacing(10)
        icon = QLabel()
        icon.setObjectName("titleIcon")
        icon.setFixedSize(24, 24)
        icon_path = window._icon_path()
        if icon_path:
            pixmap = QPixmap(str(icon_path)).scaled(24, 24, Qt.KeepAspectRatio, Qt.SmoothTransformation)
            icon.setPixmap(pixmap)
        layout.addWidget(icon)
        title = QLabel("Android ROM Toolkit")
        title.setObjectName("windowTitle")
        layout.addWidget(title)
        subtitle = QLabel("Windows 工作台")
        subtitle.setObjectName("windowSubtitle")
        layout.addWidget(subtitle)
        layout.addStretch(1)
        self.minimize = self._button("—", "最小化", "windowMin")
        self.maximize = self._button("□", "最大化", "windowMax")
        self.close_button = self._button("×", "关闭", "windowClose")
        self.minimize.clicked.connect(window.showMinimized)
        self.maximize.clicked.connect(window._toggle_maximize)
        self.close_button.clicked.connect(window.close)
        layout.addWidget(self.minimize)
        layout.addWidget(self.maximize)
        layout.addWidget(self.close_button)

    @staticmethod
    def _button(text, tip, object_name):
        button = QPushButton(text)
        button.setObjectName(object_name)
        button.setToolTip(tip)
        button.setFixedSize(38, 32)
        button.setFlat(True)
        return button

    def mouseDoubleClickEvent(self, event):
        if event.button() == Qt.MouseButton.LeftButton:
            self.window._toggle_maximize()
        super().mouseDoubleClickEvent(event)

    def mousePressEvent(self, event):
        if event.button() == Qt.MouseButton.LeftButton:
            self._drag_offset = event.globalPosition().toPoint() - self.window.frameGeometry().topLeft()
            event.accept()
            return
        super().mousePressEvent(event)

    def mouseMoveEvent(self, event):
        if self._drag_offset is not None and event.buttons() & Qt.MouseButton.LeftButton:
            # Restore a maximized window when the user starts dragging its
            # title bar, preserving the pointer's horizontal position.
            if self.window.isMaximized():
                pointer = event.globalPosition().toPoint()
                self.window.showNormal()
                self._drag_offset = QPoint(self.window.width() // 2, 20)
                self.window.move(pointer - self._drag_offset)
            else:
                self.window.move(event.globalPosition().toPoint() - self._drag_offset)
            event.accept()
            return
        super().mouseMoveEvent(event)

    def mouseReleaseEvent(self, event):
        self._drag_offset = None
        super().mouseReleaseEvent(event)


class StyledDialog(QDialog):
    """Frameless rounded dialog sharing the workbench visual language."""

    def __init__(self, parent, title, minimum_size=(420, 260)):
        super().__init__(parent)
        self.setWindowFlags(Qt.WindowType.FramelessWindowHint | Qt.WindowType.Dialog)
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground)
        self.setMinimumSize(*minimum_size)
        outer = QVBoxLayout(self)
        outer.setContentsMargins(8, 8, 8, 8)
        outer.setSpacing(0)
        panel = QFrame(objectName="dialogPanel")
        outer.addWidget(panel)
        panel_layout = QVBoxLayout(panel)
        panel_layout.setContentsMargins(0, 0, 0, 0)
        panel_layout.setSpacing(0)
        header = QFrame(objectName="dialogTitlebar")
        header_layout = QHBoxLayout(header)
        header_layout.setContentsMargins(18, 0, 8, 0)
        header_layout.setSpacing(8)
        label = QLabel(title, objectName="dialogTitle")
        header_layout.addWidget(label)
        header_layout.addStretch(1)
        close = QPushButton("×", objectName="dialogClose")
        close.setFixedSize(34, 30)
        close.setToolTip("关闭")
        close.clicked.connect(self.reject)
        header_layout.addWidget(close)
        panel_layout.addWidget(header)
        self.body = QVBoxLayout()
        self.body.setContentsMargins(18, 16, 18, 16)
        self.body.setSpacing(12)
        panel_layout.addLayout(self.body, 1)


class ArtWindow(QMainWindow):
    # Without a native frame Windows never performs the non-client hit test,
    # so the resize cursor has to follow the app's own 7px edge detection.
    _EDGE_CURSORS = {
        "tl": Qt.CursorShape.SizeFDiagCursor, "br": Qt.CursorShape.SizeFDiagCursor,
        "tr": Qt.CursorShape.SizeBDiagCursor, "bl": Qt.CursorShape.SizeBDiagCursor,
        "l": Qt.CursorShape.SizeHorCursor, "r": Qt.CursorShape.SizeHorCursor,
        "t": Qt.CursorShape.SizeVerCursor, "b": Qt.CursorShape.SizeVerCursor,
    }

    def __init__(self, controller: ArtController):
        super().__init__()
        # A Qt-drawn frame avoids the native title bar's second composition
        # surface.  The edge resize handler below keeps normal desktop window
        # behavior without relying on platform-specific non-client painting.
        self.setWindowFlags(Qt.WindowType.FramelessWindowHint | Qt.WindowType.Window)
        # A translucent top-level window flickers on Windows while shrinking
        # horizontally, so the window stays opaque and resizeEvent applies the
        # rounded mask for the window shape.
        self.controller = controller
        self.events: queue.Queue = queue.Queue()
        self.process = None
        # Synchronous controller helpers (import/archive/tool bootstrap) run
        # in a Python thread rather than the worker subprocess.  Keep a
        # separate guard so a second job cannot start while one of these is
        # still publishing files.
        self._thread_busy = False
        self.cancelled = False
        self.projects = []
        self.inputs = {}
        self.partitions = {}
        self.current_page = 0
        self._log_lines = 0
        self._action_buttons = []
        self.ui_theme = self._load_theme()
        self.setWindowTitle(f"Android ROM Toolkit for Windows  v{APP_VERSION}")
        self.setMinimumSize(900, 620)
        self.resize(1180, 760)
        self._set_icon()
        self._resize_margin = 7
        self._resize_mode = None
        self._resize_start_pos = None
        self._resize_start_geometry = None
        self._edge_cursor = None
        app = QApplication.instance()
        if app is not None:
            app.installEventFilter(self)
        self._apply_style()
        self._build_ui()
        self._enable_edge_cursor()
        self.refresh()
        self.timer = QTimer(self)
        self.timer.timeout.connect(self._poll)
        self.timer.start(80)

    def _set_icon(self):
        for path in (self._icon_path(),):
            if path.is_file():
                self.setWindowIcon(QIcon(str(path)))
                QApplication.instance().setWindowIcon(QIcon(str(path)))
                return

    def resizeEvent(self, event):
        super().resizeEvent(event)
        # Clip the translucent top-level window to the same radius as the
        # content. Maximized windows use the full desktop rectangle.
        if self.isMaximized():
            self.clearMask()
            return
        path = QPainterPath()
        path.addRoundedRect(QRectF(self.rect()), 18, 18)
        self.setMask(QRegion(path.toFillPolygon().toPolygon()))

    @staticmethod
    def _icon_path():
        root = Path(getattr(sys, "_MEIPASS", ROOT))
        for path in (root / "assets" / "android-rom-toolkit.ico",
                     ROOT / "assets" / "android-rom-toolkit.ico",
                     ROOT / "art-res" / "android-rom-toolkit.ico"):
            if path.is_file():
                return path
        return root / "assets" / "android-rom-toolkit.ico"

    def _toggle_maximize(self):
        # Maximized windows have no resizable edges; forget the cached shape
        # so the next hover move re-applies the correct cursor.
        self._edge_cursor = None
        self.unsetCursor()
        if self.isMaximized():
            self.showNormal()
            self.titlebar.maximize.setText("□")
            self.titlebar.maximize.setToolTip("最大化")
        else:
            self.showMaximized()
            self.titlebar.maximize.setText("❐")
            self.titlebar.maximize.setToolTip("还原")

    def eventFilter(self, watched, event):
        """Provide native-like edge resizing for the frameless window.

        The filter is installed on QApplication so it also receives mouse
        events delivered to child widgets.  Geometry is changed directly from
        the original rectangle and pointer delta, avoiding a layout rebuild on
        every move and keeping resize repainting smooth.
        """
        # QApplication sees events for file dialogs and other top-level
        # windows as well.  Only handle events belonging to this window's
        # widget tree; otherwise opening a native dialog could accidentally
        # begin a resize because its screen coordinates map outside our frame.
        in_window = watched is self or (isinstance(watched, QWidget) and self.isAncestorOf(watched))
        if in_window and event.type() in (QEvent.Type.MouseButtonPress,
                                          QEvent.Type.MouseMove,
                                          QEvent.Type.MouseButtonRelease):
            if self.isMaximized() or not self.isVisible():
                return super().eventFilter(watched, event)
            point = event.globalPosition().toPoint()
            local = self.mapFromGlobal(point)
            if event.type() == QEvent.Type.MouseButtonPress and event.button() == Qt.MouseButton.LeftButton:
                mode = self._resize_hit_test(local)
                if mode:
                    self._resize_mode = mode
                    self._edge_cursor = self._EDGE_CURSORS[mode]
                    self.setCursor(self._edge_cursor)
                    self._resize_start_pos = point
                    handle = self.windowHandle()
                    edges = {"l": Qt.Edge.LeftEdge, "r": Qt.Edge.RightEdge,
                             "t": Qt.Edge.TopEdge, "b": Qt.Edge.BottomEdge}
                    edge_flags = Qt.Edges()
                    for side, edge in edges.items():
                        if side in mode:
                            edge_flags |= edge
                    if handle and edge_flags and handle.startSystemResize(edge_flags):
                        self._resize_mode = None
                        return True
                    self._resize_start_geometry = self.geometry()
                    return True
            elif event.type() == QEvent.Type.MouseMove and not (event.buttons() & Qt.MouseButton.LeftButton):
                self._resize_mode = None
                self._update_edge_cursor(local)
            elif event.type() == QEvent.Type.MouseMove and self._resize_mode:
                if event.buttons() & Qt.MouseButton.LeftButton:
                    self._resize_by_delta(point)
                    return True
                self._resize_mode = None
            elif event.type() == QEvent.Type.MouseButtonRelease and self._resize_mode:
                self._resize_by_delta(point)
                self._resize_mode = None
                self._update_edge_cursor(local)
                return True
            elif event.type() == QEvent.Type.MouseButtonRelease:
                self._update_edge_cursor(local)
        return super().eventFilter(watched, event)

    def _resize_hit_test(self, point):
        margin = self._resize_margin
        x, y, width, height = point.x(), point.y(), self.width(), self.height()
        left, right = x <= margin, x >= width - margin
        top, bottom = y <= margin, y >= height - margin
        if top and left: return "tl"
        if top and right: return "tr"
        if bottom and left: return "bl"
        if bottom and right: return "br"
        if left: return "l"
        if right: return "r"
        if top: return "t"
        if bottom: return "b"
        return None

    def _resize_by_delta(self, point):
        if self._resize_start_geometry is None or self._resize_start_pos is None:
            return
        delta = point - self._resize_start_pos
        geometry = self._resize_start_geometry
        left, top, width, height = geometry.x(), geometry.y(), geometry.width(), geometry.height()
        min_width, min_height = self.minimumWidth(), self.minimumHeight()
        mode = self._resize_mode or ""
        if "l" in mode:
            new_left = min(left + delta.x(), left + width - min_width)
            width += left - new_left; left = new_left
        if "r" in mode:
            width = max(min_width, width + delta.x())
        if "t" in mode:
            new_top = min(top + delta.y(), top + height - min_height)
            height += top - new_top; top = new_top
        if "b" in mode:
            height = max(min_height, height + delta.y())
        self.setGeometry(left, top, width, height)

    def _enable_edge_cursor(self):
        # Frameless windows get no native non-client hit test, and Qt does
        # not deliver button-less mouse moves by default.  Track hover moves
        # so the edge cursor can follow the window's own hit test.
        self.setMouseTracking(True)
        for widget in self.findChildren(QWidget):
            widget.setMouseTracking(True)

    def _update_edge_cursor(self, local):
        mode = None if self.isMaximized() else self._resize_hit_test(local)
        shape = self._EDGE_CURSORS.get(mode)
        if shape == self._edge_cursor:
            return
        self._edge_cursor = shape
        if shape is None:
            self.unsetCursor()
        else:
            self.setCursor(shape)

    def _apply_style(self):
        # Fusion uses Qt's cross-platform controls and lets DWM composite one
        # backing store instead of hundreds of child windows.
        app = QApplication.instance()
        app.setStyle("Fusion")
        dark = self.ui_theme == "dark"
        palette = QPalette()
        colors = {
            QPalette.ColorRole.Window: "#101721" if dark else "#eef3fb",
            QPalette.ColorRole.WindowText: "#ecf2fc" if dark else "#142238",
            QPalette.ColorRole.Base: "#172235" if dark else "#f8fbff",
            QPalette.ColorRole.AlternateBase: "#1d293d" if dark else "#f3f7fd",
            QPalette.ColorRole.Text: "#ecf2fc" if dark else "#142238",
            QPalette.ColorRole.Button: "#223653" if dark else "#eef3fb",
            QPalette.ColorRole.ButtonText: "#ecf2fc" if dark else "#1c355b",
            QPalette.ColorRole.Highlight: "#294a72" if dark else "#d7e7ff",
            QPalette.ColorRole.HighlightedText: "#eff6ff" if dark else "#173c70",
            QPalette.ColorRole.ToolTipBase: "#172235" if dark else "#f7faff",
            QPalette.ColorRole.ToolTipText: "#ecf2fc" if dark else "#142238",
            QPalette.ColorRole.PlaceholderText: "#95a8c3" if dark else "#6c7d96",
        }
        for role, color in colors.items():
            palette.setColor(role, QColor(color))
        for role in (QPalette.ColorRole.WindowText, QPalette.ColorRole.Text,
                     QPalette.ColorRole.ButtonText, QPalette.ColorRole.HighlightedText):
            palette.setColor(QPalette.ColorGroup.Disabled, role,
                             QColor("#7487a3" if dark else "#8292aa"))
        app.setPalette(palette)
        sheet = """
            * { font-family: 'Microsoft YaHei UI'; font-size: 10pt; }
            QWidget { color: #142238; }
            QMainWindow { background: transparent; }
            QWidget#root, QWidget#windowBody, QStackedWidget { background: #eef3fb; }
            QWidget#root { border-radius: 18px; }
            QFrame#titlebar { background: qlineargradient(x1:0, y1:0, x2:1, y2:0, stop:0 #e6edff, stop:0.52 #f6f8ff, stop:1 #e6f8f6); border-bottom: 1px solid #d4e0f2; }
            QFrame#dialogPanel { background: #f7faff; border: 1px solid #c9d9ef; border-radius: 16px; }
            QFrame#dialogTitlebar { background: qlineargradient(x1:0, y1:0, x2:1, y2:0, stop:0 #e6edff, stop:1 #e7f7f4); border-top-left-radius: 16px; border-top-right-radius: 16px; min-height: 44px; }
            QLabel#dialogTitle { font-size: 11pt; font-weight: 700; color: #1b355b; }
            QPushButton#dialogClose { border: 0; border-radius: 7px; background: transparent; color: #61728b; font-size: 16pt; padding: 0; }
            QPushButton#dialogClose:hover { background: #e05e78; color: white; }
            QLabel#windowTitle { font-size: 11pt; font-weight: 700; color: #17253c; }
            QLabel#windowSubtitle { color: #6e7d95; font-size: 9pt; }
            QLabel#titleIcon { background: transparent; }
            QPushButton#windowMin, QPushButton#windowMax, QPushButton#windowClose { border: 0; border-radius: 7px; background: transparent; color: #52627a; font-size: 14pt; padding: 0; }
            QPushButton#windowMin:hover, QPushButton#windowMax:hover { background: rgba(77, 112, 172, 35); color: #1e3a63; }
            QPushButton#windowClose:hover { background: #df5d78; color: white; }
            QFrame#sidebar { background: qlineargradient(x1:0, y1:0, x2:0, y2:1, stop:0 #e7edfb, stop:0.48 #e9f4ff, stop:1 #e2f5f2); border-right: 1px solid #d5e0f0; }
            QScrollArea#pageScroll { background: transparent; border: 0; }
            QScrollBar:vertical { background: transparent; width: 10px; margin: 5px 0; }
            QScrollBar::handle:vertical { background: #b8c9e3; border-radius: 5px; min-height: 32px; }
            QScrollBar::add-line:vertical, QScrollBar::sub-line:vertical { height: 0; }
            QFrame#card, QGroupBox { background: qlineargradient(x1:0, y1:0, x2:1, y2:1, stop:0 rgba(255,255,255,235), stop:1 rgba(241,248,255,220)); border: 1px solid rgba(196,211,232,210); border-radius: 14px; }
            QGroupBox { margin-top: 12px; padding: 18px 12px 12px 12px; }
            QGroupBox::title { subcontrol-origin: margin; left: 16px; padding: 0 7px; font-weight: 700; color: #1c3356; background: #eef3fb; }
            QLabel#muted { color: #6c7d96; }
            QLabel#dialogHint { color: #466b9f; font-weight: 700; padding-bottom: 2px; }
            QLabel#title { font-size: 20pt; font-weight: 750; color: #14294a; }
            QPushButton { border: 1px solid #b9cce6; border-radius: 9px; padding: 8px 15px; background: qlineargradient(x1:0, y1:0, x2:1, y2:1, stop:0 rgba(255,255,255,245), stop:0.58 rgba(239,246,255,235), stop:1 rgba(231,249,246,230)); color: #1c355b; }
            QPushButton#secondary { min-height: 34px; font-weight: 600; }
            QPushButton:hover { background: qlineargradient(x1:0, y1:0, x2:1, y2:1, stop:0 #f9fcff, stop:0.58 #e0edff, stop:1 #d9f5f0); border-color: #638bd2; }
            QPushButton:pressed { background: #d2e1fb; padding-top: 9px; }
            QPushButton#primary { color: white; background: qlineargradient(x1:0, y1:0, x2:1, y2:0, stop:0 #3c70d6, stop:1 #517fde); border-color: #3c70d6; font-weight: 650; }
            QPushButton#primary:hover { background: #315dbb; }
            QPushButton#primary:pressed { background: #264d9e; }
            QPushButton:disabled { color: #9daabe; background: #e5ebf4; }
            QListWidget#nav { background: transparent; border: 0; outline: 0; }
            QListWidget#nav::item { padding: 12px 14px; margin: 4px 0; border-radius: 9px; color: #60718d; }
            QListWidget#nav::item:hover { background: rgba(255,255,255,135); color: #274774; }
            QListWidget#nav::item:selected { background: qlineargradient(x1:0, y1:0, x2:1, y2:0, stop:0 #d4e3ff, stop:1 #dff4f3); color: #173c70; font-weight: 700; }
            QLineEdit, QComboBox, QSpinBox { background: rgba(255,255,255,235); border: 1px solid #c4d1e5; border-radius: 7px; padding: 6px; selection-background-color: #8eb2ee; }
            QLineEdit:focus, QComboBox:focus, QSpinBox:focus { border: 1px solid #638bd2; }
            QAbstractItemView { color: #142238; selection-background-color: #d7e7ff; selection-color: #173c70; }
            QComboBox QAbstractItemView, QListWidget { background: #f8fbff; color: #142238; border: 1px solid #c9d9ef; border-radius: 9px; padding: 4px; outline: 0; selection-background-color: #d7e7ff; selection-color: #173c70; }
            QComboBox QAbstractItemView::item, QListWidget::item { padding: 8px 10px; border-radius: 7px; }
            QComboBox QAbstractItemView::item:hover, QListWidget::item:hover { background: #e7f0ff; color: #142238; }
            QComboBox QAbstractItemView::item:selected, QListWidget::item:selected { background: #d7e7ff; color: #173c70; }
            QTableWidget { background: rgba(255,255,255,220); alternate-background-color: #f3f7fd; border: 1px solid #cedbeb; border-radius: 9px; gridline-color: #e3eaf3; selection-background-color: #d5e6ff; selection-color: #173c70; }
            QHeaderView::section { background: #e6edf7; padding: 8px; border: 0; font-weight: 650; color: #365174; }
            QPlainTextEdit { background: #f2f6fb; border: 1px solid #cedbeb; border-radius: 8px; font-family: Consolas; }
            QProgressBar { border: 0; background: #dfe8f4; border-radius: 5px; height: 9px; text-visible: false; }
            QProgressBar::chunk { background: qlineargradient(x1:0, y1:0, x2:1, y2:0, stop:0 #3d73d9, stop:1 #51b6c3); border-radius: 5px; }
            QTabWidget::pane { border: 1px solid #d2deee; border-radius: 10px; background: rgba(255,255,255,110); top: -1px; }
            QTabBar::tab { background: transparent; color: #6d7d95; padding: 9px 16px; margin-right: 3px; border-radius: 8px; }
            QTabBar::tab:hover { background: #e6effe; }
            QTabBar::tab:selected { background: #d6e5ff; color: #204a85; font-weight: 700; }
            QCheckBox { spacing: 7px; color: #51647f; }
            QSplitter::handle { background: #d4dfed; }
            QDialogButtonBox QPushButton { min-width: 78px; }
        """
        if self.ui_theme == "dark":
            sheet += """
                QWidget { color: #ecf2fc; }
                QMainWindow { background: transparent; }
                QWidget#root, QWidget#windowBody, QStackedWidget { background: #101721; }
                QFrame#dialogPanel { background: #172235; border-color: #38506e; }
                QFrame#dialogTitlebar { background: qlineargradient(x1:0, y1:0, x2:1, y2:0, stop:0 #1b2b48, stop:1 #173737); border-color: #38506e; }
                QLabel#dialogTitle { color: #edf4ff; }
                QPushButton#dialogClose { color: #b9c9e1; }
                QFrame#titlebar { background: qlineargradient(x1:0, y1:0, x2:1, y2:0, stop:0 #192743, stop:0.52 #1d2638, stop:1 #173736); border-color: #2f4463; }
                QLabel#windowTitle { color: #edf4ff; } QLabel#windowSubtitle { color: #9eafc9; }
                QPushButton#windowMin, QPushButton#windowMax, QPushButton#windowClose { color: #b9c9e1; }
                QPushButton#windowMin:hover, QPushButton#windowMax:hover { background: rgba(120, 160, 230, 55); color: #fff; }
                QFrame#sidebar { background: qlineargradient(x1:0, y1:0, x2:0, y2:1, stop:0 #172239, stop:0.5 #15283a, stop:1 #143331); border-color: #2b3e57; }
                QScrollBar::handle:vertical { background: #405b7e; }
                QFrame#card, QGroupBox, QTableWidget, QLineEdit, QComboBox, QSpinBox { background: rgba(26,37,55,230); border-color: #334962; }
                QGroupBox::title { background: #101721; color: #d5e3fb; }
                QLabel#muted { color: #95a8c3; }
                QLabel#dialogHint { color: #b9d5ff; }
                QLabel#title { color: #edf4ff; }
                QPushButton { background: qlineargradient(x1:0, y1:0, x2:1, y2:1, stop:0 #223653, stop:1 #1a3039); color: #ecf2fc; border-color: #3c526f; }
                QPushButton:pressed { background: #14243b; }
                QPushButton:hover { background: #263d60; }
                QPushButton:disabled { color: #7487a3; background: #1b283a; border-color: #33415a; }
                QLineEdit:disabled, QComboBox:disabled, QSpinBox:disabled { color: #7487a3; }
                QListWidget#nav::item { color: #aebed5; }
                QListWidget#nav::item:hover { background: #263d60; color: #ecf2fc; }
                QListWidget#nav::item:selected { background: #294467; color: #f4f8ff; }
                QPlainTextEdit { background: #101925; color: #cbd9ef; border-color: #33415a; }
                QTableWidget { alternate-background-color: #1d293d; gridline-color: #2a3850; selection-background-color: #294a72; selection-color: #eff6ff; }
                QHeaderView::section { background: #202e44; color: #c8d8ef; }
                QTabBar::tab:selected { background: #294a72; color: #eff6ff; }
                QTabWidget::pane { border-color: #324860; background: rgba(20,31,46,140); }
                QAbstractItemView { color: #ecf2fc; selection-background-color: #294a72; selection-color: #eff6ff; }
                QComboBox QAbstractItemView, QListWidget { background: #172235; color: #ecf2fc; border-color: #38506e; selection-background-color: #294a72; selection-color: #eff6ff; }
                QComboBox QAbstractItemView::item:hover, QListWidget::item:hover { background: #263d60; color: #ecf2fc; }
                QComboBox QAbstractItemView::item:selected, QListWidget::item:selected { background: #294a72; color: #eff6ff; }
                QCheckBox { color: #aebed5; }
                QSplitter::handle { background: #2f4158; }
            """
        app.setStyleSheet(sheet)

    def _settings_path(self):
        path = self.controller.root / "art-res" / "ui-settings.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        return path

    def _load_theme(self):
        try:
            value = json.loads(self._settings_path().read_text(encoding="utf-8")).get("theme", "light")
            return value if value in {"light", "dark"} else "light"
        except (OSError, ValueError, TypeError):
            return "light"

    def _save_theme(self):
        try:
            self._settings_path().write_text(json.dumps({"theme": self.ui_theme}, ensure_ascii=False, indent=2), encoding="utf-8")
        except OSError:
            pass

    def _change_theme(self, value):
        self.ui_theme = "dark" if value == "深色" else "light"
        self._save_theme()
        self._apply_style()

    def _build_ui(self):
        root = QWidget(objectName="root")
        self.setCentralWidget(root)
        outer = QVBoxLayout(root)
        outer.setContentsMargins(0, 0, 0, 0)
        outer.setSpacing(0)
        self.titlebar = TitleBar(self)
        outer.addWidget(self.titlebar)
        body = QWidget(objectName="windowBody")
        shell = QHBoxLayout(body)
        shell.setContentsMargins(0, 0, 0, 0)
        shell.setSpacing(0)
        outer.addWidget(body, 1)
        sidebar = QFrame(objectName="sidebar")
        sidebar.setFixedWidth(225)
        side_layout = QVBoxLayout(sidebar)
        side_layout.setContentsMargins(20, 28, 20, 20)
        brand = QLabel("▣  A.R.T")
        brand.setStyleSheet("font-size: 19pt; font-weight: 700; color: #234a83;")
        side_layout.addWidget(brand)
        sub = QLabel("ANDROID ROM TOOLKIT")
        sub.setObjectName("muted")
        side_layout.addWidget(sub)
        side_layout.addSpacing(22)
        self.nav = QListWidget(objectName="nav")
        self.nav.addItems(["工作台", "镜像处理", "工具链", "高级工具", "MCP 连接"])
        self.nav.currentRowChanged.connect(self._show_page)
        side_layout.addWidget(self.nav)
        side_layout.addStretch()
        foot = QLabel("Windows · Linux\n桌面界面  /  CLI  /  MCP")
        foot.setObjectName("muted")
        side_layout.addWidget(foot)
        shell.addWidget(sidebar)
        main = QWidget()
        ml = QVBoxLayout(main)
        ml.setContentsMargins(28, 22, 28, 18)
        header = QHBoxLayout()
        titles = QVBoxLayout()
        self.page_title = QLabel("工作台", objectName="title")
        self.page_subtitle = QLabel("管理 ROM 工程，保留每次构建的输入、工作区和产物", objectName="muted")
        titles.addWidget(self.page_title); titles.addWidget(self.page_subtitle)
        header.addLayout(titles); header.addStretch()
        header.addWidget(QLabel("当前工程"))
        self.project_combo = StyledComboBox()
        self.project_combo.setMinimumWidth(190)
        self.project_combo.currentTextChanged.connect(self._project_changed)
        header.addWidget(self.project_combo)
        ml.addLayout(header)
        self.pages = QStackedWidget()
        self.pages.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Preferred)
        page_scroll = QScrollArea()
        page_scroll.setObjectName("pageScroll")
        page_scroll.setWidgetResizable(True)
        page_scroll.setFrameShape(QFrame.Shape.NoFrame)
        page_scroll.setHorizontalScrollBarPolicy(Qt.ScrollBarPolicy.ScrollBarAlwaysOff)
        page_scroll.setWidget(self.pages)
        ml.addWidget(page_scroll, 1)
        self.status = QLabel("就绪", objectName="muted")
        ml.addWidget(self.status)
        shell.addWidget(main, 1)
        self._workspace_page(); self._images_page(); self._runtime_page(); self._advanced_page(); self._mcp_page()
        self.nav.setCurrentRow(0)

    def _card(self, title, subtitle=""):
        box = QGroupBox(title, objectName="card")
        lay = QVBoxLayout(box)
        if subtitle:
            label = QLabel(subtitle, objectName="muted")
            lay.addWidget(label)
        return box, lay

    def _table(self, headers, select=QTableWidget.ExtendedSelection):
        table = QTableWidget(0, len(headers))
        table.setHorizontalHeaderLabels(headers)
        table.setSelectionBehavior(QTableWidget.SelectRows)
        table.setSelectionMode(select)
        table.setAlternatingRowColors(True)
        table.setShowGrid(False)
        table.setWordWrap(False)
        table.setTextElideMode(Qt.TextElideMode.ElideMiddle)
        table.setEditTriggers(QAbstractItemView.EditTrigger.NoEditTriggers)
        table.verticalHeader().setDefaultSectionSize(36)
        table.horizontalHeader().setSectionResizeMode(QHeaderView.Stretch)
        table.verticalHeader().setVisible(False)
        return table

    def _selection_bar(self, table, label):
        """Create a shared select-all and selection-count row."""
        row = QHBoxLayout(); row.setSpacing(8)
        toggle = QCheckBox("全选")
        count = QLabel(objectName="muted")
        toggle.toggled.connect(lambda checked, target=table: self._set_table_selection(target, checked))
        table.itemSelectionChanged.connect(lambda target=table, box=toggle, text=count, name=label: self._update_table_selection(target, box, text, name))
        # Row insertion/removal does not consistently emit itemSelectionChanged
        # on every Qt platform.  Keep the counter correct while a project is
        # refreshed, even when the current selection is empty.
        model = table.model()
        refresh_count = lambda *args, target=table, box=toggle, text=count, name=label: self._update_table_selection(target, box, text, name)
        model.rowsInserted.connect(refresh_count)
        model.rowsRemoved.connect(refresh_count)
        model.modelReset.connect(refresh_count)
        row.addWidget(toggle); row.addWidget(count); row.addStretch()
        self._update_table_selection(table, toggle, count, label)
        return row

    @staticmethod
    def _set_table_selection(table, checked):
        table.blockSignals(True)
        table.clearSelection()
        if checked and table.rowCount():
            table.selectAll()
        table.blockSignals(False)
        table.itemSelectionChanged.emit()

    @staticmethod
    def _update_table_selection(table, toggle, count, label):
        # Qt can deliver a queued model signal while the parent window is
        # being torn down.  In that short interval the Python wrapper still
        # exists but its C++ table has already been deleted.
        try:
            selection_model = table.selectionModel()
            selected = len(selection_model.selectedRows()) if selection_model else 0
            total = table.rowCount()
        except RuntimeError:
            return
        toggle.blockSignals(True)
        toggle.setChecked(total > 0 and selected == total)
        toggle.blockSignals(False)
        count.setText(f"已选 {selected}/{total}")

    def _workspace_page(self):
        page = QWidget(); layout = QVBoxLayout(page)
        layout.setContentsMargins(4, 4, 12, 18); layout.setSpacing(16)
        stats = QHBoxLayout(); self.stat_labels = []
        for title, detail in (("工程", "INPUT / WORKSPACE / OUT"), ("输入文件", "原始镜像与 ROM 文件"), ("产物", "已完成的输出文件")):
            box, bl = self._card(title, detail); box.setMinimumWidth(170); value = QLabel("0"); value.setStyleSheet("font-size: 24pt; font-weight: 700; color:#376fd1;")
            bl.addWidget(value); stats.addWidget(box); self.stat_labels.append(value)
        layout.addLayout(stats)
        splitter = QSplitter(Qt.Horizontal)
        box, bl = self._card("工程列表", "双击工程进入镜像处理"); box.setMinimumWidth(500)
        self.project_table = self._table(["工程", "状态", "输入", "产物"], QTableWidget.SingleSelection)
        self.project_table.itemSelectionChanged.connect(self._select_project)
        self.project_table.cellDoubleClicked.connect(lambda *_: self.nav.setCurrentRow(1))
        bl.addWidget(self.project_table)
        row = QHBoxLayout(); b = self._button("刷新", self.refresh); row.addWidget(b); row.addStretch(); row.addWidget(self._button("打开工程目录", self._open_project)); row.addWidget(self._button("删除工程", self._delete_project)); bl.addLayout(row)
        splitter.addWidget(box)
        box2, bl2 = self._card("新建工程", "独立目录便于保留原始输入和每次构建的工作现场")
        self.new_name = QLineEdit(); self.new_name.setPlaceholderText("例如 DNA_MAYFLY_ORIGIN")
        bl2.addWidget(QLabel("工程名称", objectName="muted")); bl2.addWidget(self.new_name); bl2.addWidget(self._button("创建工程", self._create_project, True)); bl2.addSpacing(12)
        bl2.addWidget(QLabel("快速开始\n01 创建或选择工程\n02 导入镜像文件\n03 提取后编辑工作区\n04 回包并检查产物", objectName="muted")); bl2.addStretch()
        splitter.addWidget(box2); splitter.setSizes([700, 300]); splitter.setChildrenCollapsible(False); layout.addWidget(splitter, 1)
        self.pages.addWidget(page)

    def _images_page(self):
        page = QWidget(); page.setMinimumHeight(820); layout = QVBoxLayout(page)
        layout.setContentsMargins(4, 4, 12, 18); layout.setSpacing(14)
        box, bl = self._card("镜像与分区", "先导入输入，再选择任务；分区列表和日志各自保留可用空间")
        top = QHBoxLayout(); top.setSpacing(8)
        top.addWidget(self._button("导入文件", self._import_files, True)); top.addWidget(self._button("导入 ROM ZIP", self._import_archive)); top.addWidget(self._button("刷新", self.refresh_inputs)); top.addStretch(); top.addWidget(self._button("打开输出", lambda: self._open_project("OUT")))
        bl.addLayout(top)
        tabs = QTabWidget(); tabs.setMinimumHeight(500); bl.addWidget(tabs, 1)
        input_tab = QWidget(); il = QVBoxLayout(input_tab); il.setContentsMargins(8, 8, 8, 8); il.setSpacing(12)
        self.input_table = self._table(["文件（格式）", "大小"]); self.input_table.setMinimumHeight(240); il.addWidget(self.input_table, 1); il.addLayout(self._selection_bar(self.input_table, "输入文件"))
        action_row = QHBoxLayout(); action_row.setSpacing(8); action_row.addWidget(self._button("提取所选", self._extract, True)); self.deep = QCheckBox("Payload / super 继续解包内部 IMG"); self.deep.setChecked(True); action_row.addWidget(self.deep); action_row.addStretch(); action_row.addWidget(self._button("转为 Sparse", lambda: self._convert("sparse"))); action_row.addWidget(self._button("转为 RAW", lambda: self._convert("raw"))); il.addLayout(action_row)
        format_row = QHBoxLayout(); format_row.setSpacing(8); format_row.addWidget(QLabel("批量解包类型", objectName="muted")); self.extract_type = StyledComboBox(); self.extract_type.addItem("IMG / Sparse / Boot", "img"); self.extract_type.addItem("Payload.bin", "payload"); self.extract_type.addItem("new.dat", "dat"); self.extract_type.addItem("new.dat.br", "dat.br"); self.extract_type.addItem("WIN 分片", "win"); self.extract_type.addItem("super.img", "super"); format_row.addWidget(self.extract_type, 1); format_row.addWidget(self._button("按类型提取", self._extract_selected_type, True)); il.addLayout(format_row); tabs.addTab(input_tab, "输入文件")
        part_tab = QWidget(); pl = QVBoxLayout(part_tab); pl.setContentsMargins(8, 8, 8, 8); pl.setSpacing(12)
        self.partition_table = self._table(["分区", "原文件系统"]); self.partition_table.setMinimumHeight(300); pl.addWidget(self.partition_table, 1); pl.addLayout(self._selection_bar(self.partition_table, "工作区分区"))
        row = QHBoxLayout(); row.setSpacing(8); row.addWidget(self._button("回包所选分区", self._repack, True)); row.addWidget(self._button("打开工作区", lambda: self._open_project("WORKSPACE"))); row.addStretch(); row.addWidget(QLabel("回包格式")); self.repack_target = StyledComboBox(); self.repack_target.addItems(["IMG", "DAT", "DAT.BR"]); row.addWidget(self.repack_target); self.sparse = QCheckBox("输出 Sparse"); row.addWidget(self.sparse); pl.addLayout(row); tabs.addTab(part_tab, "工作区分区")
        super_tab = QWidget(); sl = QVBoxLayout(super_tab); sl.setContentsMargins(8, 8, 8, 8); sl.setSpacing(12)
        self.super_table = self._table(["镜像（格式）", "来源", "大小"]); self.super_table.setMinimumHeight(260); sl.addWidget(self.super_table, 1); sl.addLayout(self._selection_bar(self.super_table, "super 镜像"))
        row = QHBoxLayout(); row.setSpacing(8); row.addWidget(self._button("合成 super.img", self._repack_super, True)); row.addStretch(); row.addWidget(QLabel("类型")); self.super_type = StyledComboBox(); self.super_type.addItems(["A-only", "A/B", "Virtual A/B"]); row.addWidget(self.super_type); self.super_sparse = QCheckBox("Sparse 输出"); row.addWidget(self.super_sparse); sl.addLayout(row); tabs.addTab(super_tab, "合成 super")
        bl.addStretch(0); layout.addWidget(box, 1)
        logbox, ll = self._card("任务日志", "后台任务输出、工具链下载和校验结果"); prog = QHBoxLayout(); self.progress = QProgressBar(); self.progress.setRange(0, 0); self.progress.hide(); prog.addWidget(self.progress, 1); self.cancel_btn = self._button("取消任务", self._cancel); self.cancel_btn.setEnabled(False); prog.addWidget(self.cancel_btn); ll.addLayout(prog); self.log = QPlainTextEdit(); self.log.setReadOnly(True); self.log.setMaximumBlockCount(20000); self.log.setMinimumHeight(150); ll.addWidget(self.log); layout.addWidget(logbox)
        self.pages.addWidget(page)

    def _runtime_page(self):
        page = QWidget(); layout = QVBoxLayout(page)
        box, bl = self._card("界面外观", "Qt 使用系统级窗口合成；浅色主题为默认")
        row = QHBoxLayout(); row.addWidget(QLabel("主题")); self.theme = StyledComboBox(); self.theme.addItems(["浅色", "深色"]); self.theme.setCurrentText("深色" if self.ui_theme == "dark" else "浅色"); self.theme.currentTextChanged.connect(self._change_theme); row.addWidget(self.theme); row.addStretch(); bl.addLayout(row); layout.addWidget(box)
        box, bl = self._card("运行后端", "Windows 原生无需 WSL；缺失工具可自动补齐")
        row = QHBoxLayout(); self.backend = StyledComboBox(); self.backend.addItems(["native", "wsl"]); self.tool_dir = QLineEdit(); row.addWidget(self.backend); row.addWidget(self.tool_dir, 1); row.addWidget(self._button("浏览", self._browse_tools)); row.addWidget(self._button("保存配置", self._save_tools, True)); bl.addLayout(row); self.backend_label = QLabel(objectName="muted"); bl.addWidget(self.backend_label); bl.addWidget(self._button("自动补齐 Windows 工具", self._bootstrap_tools)); layout.addWidget(box)
        box, bl = self._card("功能可用性", "可用状态依据工具文件检测；实际命令执行结果以任务日志为准")
        self.capability_table = self._table(["功能", "状态", "工具"]); bl.addWidget(self.capability_table); layout.addWidget(box, 1); self.pages.addWidget(page)
        box, bl = self._card("CLI 高级设置", "与原版命令行菜单共用 settings.json")
        form = QGridLayout(); self.cli_settings = {}
        setting_defs = (("REPACK_EROFS_IMG", "镜像类型", ("0 · EXT4", "1 · EROFS")),
                        ("REPACK_SPARSE_IMG", "镜像格式", ("0 · RAW", "1 · Sparse")),
                        ("REPACK_TO_RW", "EXT4 动态分区", ("0 · RO", "1 · RW")),
                        ("RESIZE_IMG", "EXT4 压缩空间", ("0 · 否", "1 · 是")),
                        ("RESIZE_EROFSIMG", "EROFS 压缩算法", ("0 · 无", "1 · LZ4HC", "2 · LZ4")),
                        ("EROFS_LEVEL", "EROFS 压缩等级", tuple(str(i) for i in range(1, 13))),
                        ("EROFS_OLD_KERNEL", "EROFS 旧内核兼容", ("0 · 否", "1 · 是")),
                        ("REPACK_BR_LEVEL", "BROTLI 等级", tuple(str(i) for i in range(10))),
                        ("UNPACK_SPLIT_DAT", "DAT 分段数", ("5", "10", "15", "20", "30")),
                        ("SUPER_SIZE", "SUPER 总大小", ("9126805504", "6710886400", "8589934592")),
                        ("GROUP_NAME", "SUPER 分组名", ("qti_dynamic_partitions", "google_dynamic_partitions")),
                        ("UTC", "镜像时间戳", ("LIVE", "0")),
                        ("BOOT_SKIP_RAMDISK", "跳过 Ramdisk", ("0 · 否", "1 · 是")))
        values = self.controller.get_settings()
        for index, (key, title, choices) in enumerate(setting_defs):
            row, col = divmod(index, 2); form.addWidget(QLabel(title, objectName="muted"), row, col * 2)
            combo = StyledComboBox(); combo.addItems(list(choices)); current = str(values.get(key, ""))
            for choice_index, choice in enumerate(choices):
                if choice.startswith(current + " ") or choice == current:
                    combo.setCurrentIndex(choice_index); break
            combo.setProperty("settingKey", key); self.cli_settings[key] = combo; form.addWidget(combo, row, col * 2 + 1)
        bl.addLayout(form); bl.addWidget(self._button("保存 CLI 设置", self._save_cli_settings, True)); layout.addWidget(box)

    def _advanced_page(self):
        page = QWidget(); layout = QVBoxLayout(page)
        avb, al = self._card("AVB / VBMeta", "解析、验证、去除或添加镜像 AVB footer；命令在后台线程执行")
        row = QHBoxLayout(); self.avb_path = QLineEdit(); self.avb_path.setPlaceholderText("选择 .img 镜像")
        row.addWidget(self.avb_path, 1); row.addWidget(self._button("浏览", self._browse_avb)); al.addLayout(row)
        row = QHBoxLayout(); row.addWidget(self._button("解析信息", self._avb_info)); row.addWidget(self._button("验证签名", self._avb_verify)); row.addWidget(self._button("去除签名", self._avb_erase)); row.addStretch(); al.addLayout(row)
        row2 = QHBoxLayout(); self.avb_kind = StyledComboBox(); self.avb_kind.addItems(["Hash footer", "Hashtree footer"])
        row2.addWidget(QLabel("footer 类型")); row2.addWidget(self.avb_kind); row2.addStretch(); row2.addWidget(self._button("添加 footer", self._avb_add, True)); al.addLayout(row2)
        key_row = QHBoxLayout(); self.avb_key_mode = StyledComboBox()
        self.avb_key_mode.addItem("无密钥（不签名）", None)
        self.avb_key_mode.addItem("内置 RSA2048 测试密钥", "builtin:rsa2048")
        self.avb_key_mode.addItem("内置 RSA4096 测试密钥", "builtin:rsa4096")
        self.avb_key_mode.addItem("自定义密钥", "custom")
        self.avb_key_mode.setCurrentIndex(2)
        self.avb_key = QLineEdit(); self.avb_key.setPlaceholderText("选择 PEM 格式 RSA 私钥")
        self.avb_key_browse = self._button("选择密钥", self._browse_avb_key)
        key_row.addWidget(QLabel("签名密钥")); key_row.addWidget(self.avb_key_mode); key_row.addWidget(self.avb_key, 1); key_row.addWidget(self.avb_key_browse); al.addLayout(key_row)
        self.avb_key_hint = QLabel(objectName="muted"); self.avb_key_hint.setWordWrap(True); al.addWidget(self.avb_key_hint)
        self.avb_key_mode.currentIndexChanged.connect(self._avb_key_changed)
        self._avb_key_changed()
        self.avb_output = QPlainTextEdit(); self.avb_output.setReadOnly(True); self.avb_output.setMaximumBlockCount(3000); self.avb_output.setMinimumHeight(100); al.addWidget(self.avb_output); layout.addWidget(avb)
        ota, ol = self._card("OTA 工作区", "管理 OTA_WORK/sign-key、stock-zip 和 input-img；与原版 payload OTA 菜单共用目录")
        row = QHBoxLayout(); self.ota_zip = StyledComboBox(); self.ota_zip.setMinimumWidth(180); self.ota_zip.currentTextChanged.connect(self._ota_select)
        row.addWidget(QLabel("目标 OTA")); row.addWidget(self.ota_zip, 1); row.addWidget(self._button("刷新状态", self._refresh_ota)); row.addWidget(self._button("打开 OTA_WORK", lambda: self._open_project("OTA_WORK"))); ol.addLayout(row)
        row = QHBoxLayout(); row.addWidget(self._button("导入 OTA ZIP", self._ota_import_zip)); row.addWidget(self._button("导入替换镜像", self._ota_import_images)); row.addStretch(); ol.addLayout(row)
        row = QHBoxLayout(); self.ota_key_status = QLabel(objectName="muted"); row.addWidget(self.ota_key_status, 1); self.ota_disable_avb = QCheckBox("禁用 AVB 修补"); row.addWidget(self.ota_disable_avb); row.addWidget(self._button("生成密钥", self._ota_generate)); row.addWidget(self._button("修补 OTA", self._ota_patch, True)); row.addWidget(self._button("验证 OTA", self._ota_verify, True)); ol.addLayout(row)
        row = QHBoxLayout(); row.addWidget(QLabel("super 动态分区", objectName="muted")); self.ota_super = QLineEdit(); self.ota_super.setPlaceholderText("可选：新增分区名，逗号分隔，如 vendor_dlkm"); row.addWidget(self.ota_super, 1); ol.addLayout(row)
        self.ota_files = QPlainTextEdit(); self.ota_files.setReadOnly(True); self.ota_files.setMinimumHeight(110); ol.addWidget(self.ota_files); layout.addWidget(ota, 1)
        plugins, pl = self._card("插件 / 子模块", "对应原版 CLI 的 sub 入口；插件只安装包含 run.sh 的 ZIP")
        self.plugin_list = QListWidget(); self.plugin_list.setMinimumHeight(120); pl.addWidget(self.plugin_list)
        row = QHBoxLayout(); row.addWidget(self._button("刷新插件", self._refresh_plugins)); row.addWidget(self._button("安装插件 ZIP", self._install_plugin)); row.addWidget(self._button("删除选中插件", self._remove_plugin)); row.addStretch(); pl.addLayout(row); layout.addWidget(plugins)
        self.pages.addWidget(page)
        self._refresh_plugins()

    def _browse_avb(self):
        path, _ = QFileDialog.getOpenFileName(self, "选择 AVB 镜像", filter="镜像 (*.img *.bin);;所有文件 (*.*)")
        if path: self.avb_path.setText(path)

    def _browse_avb_key(self):
        path, _ = QFileDialog.getOpenFileName(self, "选择 AVB 密钥", filter="RSA 私钥 (*.pem *.key);;所有文件 (*.*)")
        if path:
            self.avb_key_mode.setCurrentIndex(3)
            self.avb_key.setText(path)

    def _avb_key_changed(self, index=None):
        selected = self.avb_key_mode.currentData()
        custom = selected == "custom"
        self.avb_key.setEnabled(custom)
        self.avb_key_browse.setEnabled(custom)
        if custom:
            self.avb_key_hint.setText("使用自定义 RSA 私钥；签名算法根据密钥位数自动选择。")
        elif selected:
            self.avb_key_hint.setText("内置密钥为公开测试密钥；刷写时需与设备信任的公钥匹配。")
        else:
            self.avb_key_hint.setText("添加未签名的 AVB footer，签名算法为 NONE。")

    def _avb_call(self, fn, message):
        path = self.avb_path.text().strip()
        if not path: QMessageBox.information(self, "选择镜像", "请先选择镜像文件。"); return
        self._thread_call(lambda: fn(path), message)

    def _avb_info(self): self._avb_call(self.controller.avb_info, "正在读取 AVB 信息…")
    def _avb_verify(self): self._avb_call(self.controller.avb_verify, "正在验证 AVB 签名…")
    def _avb_erase(self): self._avb_call(self.controller.avb_erase_footer, "正在去除 AVB footer…")
    def _avb_add(self):
        path = self.avb_path.text().strip()
        if not path: QMessageBox.information(self, "选择镜像", "请先选择镜像文件。"); return
        key = self.avb_key_mode.currentData()
        if key == "custom":
            key = self.avb_key.text().strip()
            if not key:
                QMessageBox.information(self, "选择密钥", "请先选择自定义 RSA 私钥文件。")
                return
        kind = "hash" if self.avb_kind.currentIndex() == 0 else "hashtree"
        self._thread_call(lambda: self.controller.avb_add_footer(path, kind=kind, key=key), "正在添加 AVB footer…")

    def _refresh_ota(self):
        project = self.project_combo.currentText()
        if not project:
            # AVB tools on the same page also work with standalone images.
            # A passive page refresh must not block them with a project dialog.
            self.ota_zip.blockSignals(True); self.ota_zip.clear(); self.ota_zip.blockSignals(False)
            self.ota_key_status.setText("选择工程后管理 OTA 工作区")
            self.ota_files.clear()
            return
        try:
            status = self.controller.ota_status(project); self.ota_zip.blockSignals(True); self.ota_zip.clear(); self.ota_zip.addItems(status["stock_zips"]); self.ota_zip.setCurrentText(status["selected"]); self.ota_zip.blockSignals(False)
            keys = [name for name, present in status["keys"].items() if present]; self.ota_key_status.setText(f"密钥：{len(keys)}/{len(status['keys'])} · 输入镜像：{len(status['input_images'])} · 已签名：{len(status['signed_zips'])}")
            self.ota_files.setPlainText("stock-zip:\n  " + "\n  ".join(status["stock_zips"]) + "\n\ninput-img:\n  " + "\n  ".join(status["input_images"]) + "\n\n已输出:\n  " + "\n  ".join(status["signed_zips"]))
        except Exception as error: self.ota_key_status.setText(str(error))

    def _ota_select(self, name):
        project = self._require_project()
        if project and name: self._thread_call(lambda: self.controller.ota_select_zip(project, name), "正在选择 OTA 包…")

    def _ota_import_zip(self):
        project = self._require_project()
        if not project: return
        try:
            path, _ = QFileDialog.getOpenFileName(self, "导入 OTA ZIP", filter="OTA ZIP (*.zip)")
            if not path: return
            layout = self.controller._layout(project)
            target = layout.ota_stockzip_dir / Path(path).name; target.parent.mkdir(parents=True, exist_ok=True)
            import shutil
            shutil.copy2(path, target)
            self.controller.ota_select_zip(project, target.name); self._refresh_ota()
        except Exception as error: QMessageBox.critical(self, "导入 OTA 失败", str(error))

    def _ota_import_images(self):
        project = self._require_project()
        if not project: return
        try:
            paths, _ = QFileDialog.getOpenFileNames(self, "导入 OTA 替换镜像", filter="镜像 (*.img);;所有文件 (*.*)")
            if not paths: return
            layout = self.controller._layout(project); layout.ota_inputimg_dir.mkdir(parents=True, exist_ok=True)
            import shutil
            for path in paths: shutil.copy2(path, layout.ota_inputimg_dir / Path(path).name)
            self._refresh_ota()
        except Exception as error: QMessageBox.critical(self, "导入镜像失败", str(error))

    def _ota_generate(self):
        project = self._require_project()
        if not project: return
        self._thread_call(lambda: self.controller.ota_generate_keys(project), "正在生成 OTA 密钥…")

    def _ota_verify(self):
        project = self._require_project()
        if project: self._thread_call(lambda: self.controller.ota_verify(project), "正在验证 OTA 签名…")

    def _ota_patch(self):
        project = self._require_project()
        if project:
            names = [name.strip() for name in self.ota_super.text().replace("，", ",").split(",") if name.strip()]
            self._thread_call(lambda: self.controller.ota_patch(
                project, disable_avb=self.ota_disable_avb.isChecked(),
                super_partitions=names), "正在修补 OTA…")

    def _refresh_plugins(self):
        if not hasattr(self, "plugin_list"):
            return
        self.plugin_list.clear()
        try:
            for item in self.controller.list_plugins():
                self.plugin_list.addItem(item["name"])
        except Exception as error:
            self.status.setText(str(error))

    def _install_plugin(self):
        path, _ = QFileDialog.getOpenFileName(self, "安装插件 ZIP", filter="插件 ZIP (*.zip)")
        if path:
            self._thread_call(lambda: self.controller.install_plugin(path), "正在安装插件…")

    def _remove_plugin(self):
        item = self.plugin_list.currentItem()
        if not item:
            QMessageBox.information(self, "选择插件", "请先选择要删除的插件。")
            return
        name = item.text()
        answer = QMessageBox.question(self, "删除插件", f"确定删除插件 {name} 吗？", QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No, QMessageBox.StandardButton.No)
        if answer == QMessageBox.StandardButton.Yes:
            self._thread_call(lambda: self.controller.remove_plugin(name), "正在删除插件…")

    def _save_cli_settings(self):
        updates = {}
        for key, combo in self.cli_settings.items():
            value = combo.currentText().split(" ", 1)[0]
            updates[key] = value
        try:
            self.controller.update_settings(updates)
            self.status.setText("CLI 设置已保存")
        except Exception as error:
            QMessageBox.critical(self, "保存设置失败", str(error))

    def _mcp_page(self):
        page = QWidget(); layout = QVBoxLayout(page); box, bl = self._card("连接你的 AI 客户端", "复制配置到支持 MCP stdio 的客户端")
        command = [sys.executable, "--mcp", "--root", str(self.controller.root)] if getattr(sys, "frozen", False) else [sys.executable, str(ROOT / "Scripts" / "main.py"), "--mcp", "--root", str(self.controller.root)]
        self.mcp_config = json.dumps({"mcpServers": {"art": {"command": command[0], "args": command[1:]}}}, ensure_ascii=False, indent=2)
        edit = QPlainTextEdit(self.mcp_config); edit.setReadOnly(True); bl.addWidget(edit); bl.addWidget(self._button("复制连接配置", lambda: self._copy_config(edit), True)); bl.addWidget(QLabel("可调用工具\n工程创建 / 列表 · 输入识别 / 导入\n镜像提取 · 分区回包 · RAW / Sparse 转换\n工具链诊断 · 工作区分区列表", objectName="muted")); layout.addWidget(box, 1); self.pages.addWidget(page)

    def _button(self, text, slot, primary=False):
        b = QPushButton(text); b.setObjectName("primary" if primary else "secondary"); b.clicked.connect(slot)
        self._action_buttons.append(b)
        return b

    def _show_page(self, index):
        if index < 0: return
        self.current_page = index; self.pages.setCurrentIndex(index)
        titles = [("工作台", "管理 ROM 工程，保留每次构建的输入、工作区和产物"), ("镜像处理", "按原文件系统解包与回包，任务日志实时可见"), ("工具链", "检测依赖并配置 Windows 原生工具或 WSL"), ("高级工具", "AVB/VBMeta 与 OTA 工作区管理"), ("MCP 连接", "让支持 MCP 的客户端调用同一套工程与镜像操作")]
        self.page_title.setText(titles[index][0]); self.page_subtitle.setText(titles[index][1])
        if index == 1: self.refresh_inputs()
        if index == 3: self._refresh_ota()

    def _project_changed(self, _):
        self.refresh_inputs()

    def refresh(self):
        previous_project = self.project_combo.currentText()
        try: self.projects = self.controller.list_projects()
        except Exception as e: self.status.setText(str(e)); return
        self.project_table.setRowCount(0)
        for item in self.projects:
            row = self.project_table.rowCount(); self.project_table.insertRow(row)
            for col, value in enumerate((item["name"], STATE_NAMES.get(item["state"], item["state"]), item["input_count"], item["output_count"])): self.project_table.setItem(row, col, QTableWidgetItem(str(value)))
        names = [p["name"] for p in self.projects if p["state"] == "new"]
        self.project_combo.blockSignals(True); self.project_combo.clear(); self.project_combo.addItems(names); self.project_combo.blockSignals(False)
        if names:
            self.project_combo.setCurrentText(previous_project if previous_project in names else names[0])
        for label, value in zip(self.stat_labels, (len(self.projects), sum(p["input_count"] for p in self.projects), sum(p["output_count"] for p in self.projects))): label.setText(str(value))
        self.refresh_inputs(); self.refresh_runtime()

    def refresh_inputs(self):
        for table in (self.input_table, self.partition_table, self.super_table): table.setRowCount(0)
        self.inputs = {}; self.partitions = {}
        project = self.project_combo.currentText()
        if not project: return
        try:
            for i, item in enumerate(self.controller.list_inputs(project)):
                self.inputs[str(i)] = item; row = self.input_table.rowCount(); self.input_table.insertRow(row)
                label = image_label(item["name"], item["format"]) if item["name"].lower().endswith(".img") else item["name"]
                name = QTableWidgetItem(label)
                name.setData(Qt.UserRole, item["name"])
                self.input_table.setItem(row, 0, name)
                self.input_table.setItem(row, 1, QTableWidgetItem(size_text(item["size"])))
                if item["name"].lower().endswith(".img"): self._add_super(item["name"], "INPUT", item["size"], item["format"])
            for item in self.controller.list_partitions(project):
                self.partitions[item["name"]] = item; row = self.partition_table.rowCount(); self.partition_table.insertRow(row); self.partition_table.setItem(row, 0, QTableWidgetItem(item["name"])); self.partition_table.setItem(row, 1, QTableWidgetItem(FORMAT_NAMES.get(item["format"], item["format"])))
            for item in self.controller.list_outputs(project):
                if item["name"].lower().endswith(".img"): self._add_super(item["name"], "OUT", item["size"], self._image_format(item["path"]))
        except Exception as e: self.status.setText(str(e))

    @staticmethod
    def _image_format(path):
        try:
            from Scripts.Primary.ImageTools import get_file_type
            return get_file_type(Path(path))
        except Exception:
            return "unknown"

    def _add_super(self, name, source, size, fmt="unknown"):
        row = self.super_table.rowCount(); self.super_table.insertRow(row)
        cell = QTableWidgetItem(image_label(name, fmt))
        cell.setData(Qt.UserRole, name)
        self.super_table.setItem(row, 0, cell)
        for col, value in enumerate((source, size_text(size)), start=1): self.super_table.setItem(row, col, QTableWidgetItem(str(value)))

    def refresh_runtime(self):
        try: status = self.controller.toolchain_status()
        except Exception as e: self.backend_label.setText(str(e)); return
        self.backend.setCurrentText("wsl" if status["mode"] == "wsl" else "native")
        config = self.controller.root / "art-res" / "host-tools.local.json"
        try:
            loaded = json.loads(config.read_text(encoding="utf-8")) if config.is_file() else {}
            local = loaded if isinstance(loaded, dict) else {}
        except (OSError, ValueError, TypeError):
            local = {}
        self.tool_dir.setText(os.environ.get("ART_WINDOWS_TOOLS") or local.get("windows_tools", "")); self.backend_label.setText(f"{status['label']}  ·  {len(status['tools']) - len(status['missing'])}/{len(status['tools'])} 个外部工具已找到")
        self.capability_table.setRowCount(0)
        for name, ready in status["capabilities"].items():
            row = self.capability_table.rowCount(); self.capability_table.insertRow(row); values = (name, "可用" if ready else "缺少工具", " / ".join(CAPABILITIES[name]) or "内置 Python 实现")
            for col, value in enumerate(values): self.capability_table.setItem(row, col, QTableWidgetItem(value))

    def _require_project(self):
        project = self.project_combo.currentText()
        if not project: QMessageBox.information(self, "选择工程", "请先创建或选择工程。"); return None
        return project

    def _create_project(self):
        try: self.controller.create_project(self.new_name.text()); self.new_name.clear(); self.refresh()
        except Exception as e: QMessageBox.critical(self, "创建工程失败", str(e))

    def _delete_project(self):
        project = self._require_project()
        if not project: return
        answer = QMessageBox.question(self, "删除工程", f"确定删除工程 {project} 及其输入、工作区和产物吗？", QMessageBox.StandardButton.Yes | QMessageBox.StandardButton.No, QMessageBox.StandardButton.No)
        if answer != QMessageBox.StandardButton.Yes:
            return
        try:
            self.controller.delete_project(project)
            self.status.setText(f"已删除工程：{project}")
            self.refresh()
        except Exception as error:
            QMessageBox.critical(self, "删除工程失败", str(error))

    def _select_project(self):
        row = self.project_table.currentRow()
        if row >= 0: self.project_combo.setCurrentText(self.project_table.item(row, 0).text())

    def _import_files(self):
        project = self._require_project(); paths, _ = QFileDialog.getOpenFileNames(self, "导入镜像及 transfer.list")
        if project and paths: self._thread_call(lambda: self.controller.import_inputs(project, paths), "正在导入文件…")

    def _import_archive(self):
        project = self._require_project(); path, _ = QFileDialog.getOpenFileName(self, "选择 ROM ZIP", filter="ROM ZIP (*.zip);;所有文件 (*.*)")
        if project and path: self._thread_call(lambda: self.controller.import_rom_archive(project, path), "正在导入 ROM ZIP…")

    def _selected_inputs(self):
        return [self.inputs[str(i.row())]["path"] for i in self.input_table.selectionModel().selectedRows() if str(i.row()) in self.inputs]

    def _extract(self):
        project = self._require_project(); rows = self.input_table.selectionModel().selectedRows(); paths = self._selected_inputs()
        if not project: return
        if not paths:
            QMessageBox.information(self, "选择输入", "请先在输入文件列表中选择要提取的文件。")
            return
        # Match the CLI's selective selectors when the chosen input is a
        # payload or super container.  Mixed selections stay batch based.
        if len(rows) == 1:
            item = self.inputs.get(str(rows[0].row()))
            if item and item.get("format") in {"payload", "super"}:
                self._extract_format(item["format"])
                return
        self._start("extract", project=project, sources=paths, deep=self.deep.isChecked())

    def _extract_selected_type(self):
        """Run the selected batch extractor from the compact task selector."""
        self._extract_format(self.extract_type.currentData())

    def _extract_format(self, requested):
        project = self._require_project(); maps = {"img": {"ext", "erofs", "sparse", "boot", "vendor_boot"}, "payload": {"payload"}, "dat": {"dat"}, "dat.br": {"dat.br"}, "win": {"win"}, "super": {"super"}}
        selected = [self.inputs[str(i.row())] for i in self.input_table.selectionModel().selectedRows() if str(i.row()) in self.inputs]; matches = [x for x in selected if x["format"] in maps[requested]] or [x for x in self.inputs.values() if x["format"] in maps[requested]]
        if not project or not matches:
            if project:
                QMessageBox.information(self, "没有匹配输入", f"INPUT 中没有可用的 {FORMAT_NAMES.get(requested, requested)} 文件。")
            return
        # The CLI lets users extract only selected logical partitions from a
        # payload/super container.  Ask for that selection here; other input
        # formats keep the normal batch behavior.
        if requested in {"payload", "super"} and len(matches) == 1:
            source = matches[0]["path"]
            try:
                if requested == "payload":
                    entries = self.controller.payload_partitions(project, source)
                    names = self._choose_partitions("选择 Payload 分区", entries,
                                                    lambda item: f"{item['name']}  ·  {size_text(item.get('size', 0))}")
                    if not names:
                        if names == []:
                            QMessageBox.information(self, "选择分区", "请至少选择一个 Payload 分区。")
                        return
                    self._start("extract", project=project, sources=[source], deep=self.deep.isChecked(), payload_partitions=names)
                else:
                    entries = self.controller.super_partitions(project, source)
                    names = self._choose_partitions("选择 super 逻辑分区", entries, str)
                    if not names:
                        if names == []:
                            QMessageBox.information(self, "选择分区", "请至少选择一个 super 逻辑分区。")
                        return
                    self._start("extract", project=project, sources=[source], deep=self.deep.isChecked(), super_partitions=names)
            except Exception as error:
                QMessageBox.critical(self, "读取分区失败", str(error))
            return
        self._start("extract", project=project, sources=[x["path"] for x in matches], deep=self.deep.isChecked())

    def _choose_partitions(self, title, entries, label):
        """Return checked partition names, or None when the dialog is cancelled."""
        dialog = StyledDialog(self, title, (460, 500))
        layout = dialog.body
        hint = QHBoxLayout(); hint.setSpacing(8)
        hint.addWidget(QLabel("请选择要提取的分区", objectName="muted"))
        toggle = QCheckBox("全选")
        count = QLabel(objectName="muted")
        hint.addStretch(); hint.addWidget(toggle); hint.addWidget(count)
        layout.addLayout(hint)
        listing = QListWidget()
        listing.setSelectionMode(QAbstractItemView.SelectionMode.NoSelection)
        for entry in entries:
            name = entry.get("name") if isinstance(entry, dict) else str(entry)
            item = QListWidgetItem(label(entry) if isinstance(entry, dict) else str(entry), listing)
            item.setData(Qt.UserRole, name)
            item.setFlags(item.flags() | Qt.ItemIsUserCheckable)
            item.setCheckState(Qt.Checked)
        layout.addWidget(listing, 1)

        def update_partition_count():
            total = listing.count()
            selected = sum(
                listing.item(index).checkState() == Qt.CheckState.Checked
                for index in range(total)
            )
            toggle.blockSignals(True)
            toggle.setChecked(total > 0 and selected == total)
            toggle.blockSignals(False)
            count.setText(f"已选 {selected}/{total}")

        def set_partition_selection(checked):
            listing.blockSignals(True)
            for index in range(listing.count()):
                listing.item(index).setCheckState(
                    Qt.CheckState.Checked if checked else Qt.CheckState.Unchecked
                )
            listing.blockSignals(False)
            update_partition_count()

        toggle.toggled.connect(set_partition_selection)
        listing.itemChanged.connect(lambda *_: update_partition_count())
        update_partition_count()
        buttons = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel)
        buttons.button(QDialogButtonBox.StandardButton.Ok).setText("提取")
        buttons.button(QDialogButtonBox.StandardButton.Cancel).setText("取消")
        buttons.accepted.connect(dialog.accept); buttons.rejected.connect(dialog.reject)
        layout.addWidget(buttons)
        if dialog.exec() != QDialog.Accepted:
            return None
        return [listing.item(index).data(Qt.UserRole) for index in range(listing.count())
                if listing.item(index).checkState() == Qt.Checked]

    def _convert(self, target):
        project = self._require_project(); paths = self._selected_inputs()
        if not project: return
        if len(paths) != 1:
            QMessageBox.information(self, "选择一个文件", "转换操作一次只能选择一个镜像文件。")
            return
        self._start("convert", project=project, source=paths[0], target=target)

    def _repack(self):
        project = self._require_project(); rows = self.partition_table.selectionModel().selectedRows(); selection = [self.partition_table.item(i.row(), 0).text() for i in rows]
        if not project: return
        if not selection:
            QMessageBox.information(self, "选择分区", "请先在工作区分区列表中选择要回包的分区。")
            return
        options = self._repack_options(len(selection))
        if options is None: return
        params = {"project": project, "sparse": options.pop("sparse"), "target": {"IMG": "img", "DAT": "dat", "DAT.BR": "dat.br"}[self.repack_target.currentText()], **options}
        operation = "repack" if len(selection) == 1 else "repack_batch"
        # The single-partition worker accepts one validated name; passing the
        # one-element list used by the multi-select table makes
        # ProjectLayout.validate_component raise a confusing TypeError.
        params["partition" if operation == "repack" else "partitions"] = selection[0] if operation == "repack" else selection
        self._start(operation, **params)

    def _repack_options(self, count):
        dialog = StyledDialog(self, "回包参数", (480, 390)); form = QFormLayout(); fs = StyledComboBox(); fs.addItems(["自动（按原始文件系统）", "EXT4", "EROFS"]); size = StyledComboBox(); size.addItems(["保留原始尺寸", "自动估算", "自定义 MiB"]); custom = QLineEdit(); custom.setPlaceholderText("例如 4096"); comp = StyledComboBox(); comp.addItems(["lz4hc", "lz4", "zstd", "lzma"]); level = QSpinBox(); level.setRange(1, 12); level.setValue(9); sparse = QCheckBox("输出 Android Sparse 镜像"); form.addRow(QLabel(f"已选择 {count} 个分区", objectName="dialogHint")); form.addRow("文件系统", fs); form.addRow("镜像大小", size); form.addRow("自定义 MiB", custom); form.addRow("EROFS 压缩", comp); form.addRow("压缩等级", level); form.addRow(sparse); dialog.body.addLayout(form); buttons = QDialogButtonBox(QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel); buttons.button(QDialogButtonBox.StandardButton.Ok).setText("确定"); buttons.button(QDialogButtonBox.StandardButton.Cancel).setText("取消"); buttons.accepted.connect(dialog.accept); buttons.rejected.connect(dialog.reject); dialog.body.addWidget(buttons)
        if dialog.exec() != QDialog.Accepted: return None
        mode = {"自动（按原始文件系统）": "auto", "EXT4": "ext", "EROFS": "erofs"}[fs.currentText()]; image_size = "original" if size.currentText() == "保留原始尺寸" else "auto"
        if size.currentText() == "自定义 MiB":
            try: image_size = str(max(1, int(float(custom.text()))))
            except ValueError: QMessageBox.warning(self, "参数错误", "自定义镜像大小必须是 MiB 数字。"); return None
        return {"filesystem": mode, "image_size": image_size, "erofs_compressor": comp.currentText(), "erofs_level": level.value(), "sparse": sparse.isChecked()}

    def _repack_super(self):
        project = self._require_project()
        if not project: return
        rows = self.super_table.selectionModel().selectedRows(); sources = []
        for i in rows:
            cell = self.super_table.item(i.row(), 0)
            name = cell.data(Qt.UserRole) or cell.text()
            source = self.super_table.item(i.row(), 1).text(); sources.append(str(self.controller.root / project / source / name))
        if not sources:
            QMessageBox.information(self, "选择镜像", "请先选择要合成 super.img 的镜像。")
            return
        self._start("repack_super", project=project, sources=sources, super_type={"A-only": 0, "A/B": 1, "Virtual A/B": 2}[self.super_type.currentText()], sparse=self.super_sparse.isChecked())

    def _thread_call(self, fn, message):
        if self.process is not None or self._thread_busy:
            return
        self._thread_busy = True
        self._busy(True); self.status.setText(message)
        def run():
            try: self.events.put({"event": "result", "data": {"outputs": fn()}})
            except Exception as e: self.events.put({"event": "error", "message": str(e)})
            self.events.put({"event": "finished"})
        threading.Thread(target=run, daemon=True).start()

    def _start(self, operation, **params):
        if self.process is not None or self._thread_busy: return
        try: self.process = self.controller.start_job(self.controller.job_request(operation, **params))
        except Exception as e: QMessageBox.critical(self, "无法启动任务", str(e)); return
        self.cancelled = False; self._busy(True); self.status.setText("任务运行中…"); self._log(f"开始任务：{operation}  ·  {params.get('project', '')}")
        process = self.process
        def read():
            for line in process.stdout:
                try: self.events.put(json.loads(line))
                except ValueError: self.events.put({"event": "log", "message": line.strip()})
            process.wait(); self.events.put({"event": "finished", "code": process.returncode})
        threading.Thread(target=read, daemon=True).start()

    def _busy(self, busy):
        for button in self._action_buttons:
            button.setEnabled(not busy)
        self.cancel_btn.setEnabled(busy and self.process is not None); self.progress.setVisible(busy)

    def _poll(self):
        for _ in range(120):
            try: event = self.events.get_nowait()
            except queue.Empty: break
            kind = event.get("event")
            if kind == "log": self._log(event.get("message", ""))
            elif kind == "progress": self.status.setText(event.get("message", "任务运行中…"))
            elif kind == "error": self._log("失败：" + event.get("message", "")); self.status.setText("任务失败 · 详情见日志")
            elif kind == "result":
                data = event.get("data", {})
                avb_data = data.get("outputs") if isinstance(data, dict) else None
                if isinstance(avb_data, dict) and hasattr(self, "avb_output") and ("output" in avb_data or "operation" in avb_data):
                    self.avb_output.setPlainText(str(avb_data.get("output", "")) or json.dumps(avb_data, ensure_ascii=False, indent=2))
                outputs = data.get("outputs", []) if isinstance(data, dict) else []
                if isinstance(outputs, dict):
                    self._log(json.dumps(outputs, ensure_ascii=False, indent=2))
                    count = len(outputs)
                elif isinstance(outputs, (list, tuple)):
                    self._log_many(["输出：" + str(x) for x in outputs]); count = len(outputs)
                else:
                    self._log("输出：" + str(outputs)); count = 1
                self.status.setText(f"任务完成 · {count} 个结果")
            elif kind == "toolchain": self._log_many(["已下载工具：" + x for x in event.get("data", {}).get("downloaded", [])]); self.refresh_runtime()
            elif kind == "finished":
                self.process = None
                self._thread_busy = False
                self._busy(False)
                self.refresh()
                self._refresh_plugins()
                if self.current_page == 3:
                    self._refresh_ota()

    def _log(self, text): self._log_many([text])
    def _log_many(self, lines):
        clean = [ANSI.sub("", str(x)) for x in lines if x is not None]
        if clean: self.log.appendPlainText("\n".join(clean))

    def _cancel(self):
        if self.process and self.process.poll() is None:
            self.cancelled = True
            if os.name == "nt": subprocess.run(["taskkill", "/PID", str(self.process.pid), "/T", "/F"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, **process_options())
            else: self.process.terminate()

    def _open_project(self, folder=""):
        # QPushButton.clicked carries a checked bool.  The project-directory
        # button passes that signal directly, so normalize it before joining
        # the path; otherwise ``Path / False`` raises silently in the slot.
        if isinstance(folder, bool):
            folder = ""
        project = self._require_project()
        if not project: return
        path = (self.controller.root / project / folder).resolve()
        if not path.is_dir():
            self.status.setText(f"目录不存在：{path}")
            QMessageBox.warning(self, "打开目录失败", f"目录不存在：\n{path}")
            return
        if QDesktopServices.openUrl(QUrl.fromLocalFile(str(path))):
            self.status.setText(f"已打开：{path.name or path}")
            return
        self.status.setText(f"系统无法打开目录：{path}")
        QMessageBox.warning(self, "打开目录失败", f"系统文件管理器未能打开：\n{path}")

    def _browse_tools(self):
        path = QFileDialog.getExistingDirectory(self, "选择 Windows 原生工具目录")
        if path: self.tool_dir.setText(path)

    def _save_tools(self):
        try: self.controller.configure_tools(self.tool_dir.text(), self.backend.currentText()); self.refresh_runtime(); self.status.setText("工具链配置已保存")
        except Exception as e: QMessageBox.critical(self, "配置失败", str(e))

    def _bootstrap_tools(self):
        self._thread_call(lambda: self.controller.bootstrap_tools(), "正在检查并下载缺失的 Windows 工具…")

    def _copy_config(self, edit): QApplication.clipboard().setText(edit.toPlainText()); self.status.setText("MCP 连接配置已复制")

    def closeEvent(self, event):
        if self.process and self.process.poll() is None: self._cancel()
        event.accept()


def launch(root=None):
    # Ask Qt to use the Windows desktop OpenGL backend where available.  Qt's
    # backing store still falls back safely on machines without a usable GPU,
    # while normal Windows installs get DWM-composited resize/redraw.
    QApplication.setAttribute(Qt.ApplicationAttribute.AA_UseDesktopOpenGL)
    app = QApplication.instance() or QApplication(sys.argv)
    app.setApplicationName("Android ROM Toolkit for Windows")
    window = ArtWindow(ArtController(root or ROOT)); window.show(); return app.exec()


if __name__ == "__main__": launch()
