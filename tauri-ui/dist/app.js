/* A.R.T Tauri desktop adapter.
 *
 * The HTML above started life as a visual prototype with in-memory demo data.
 * This file keeps that layout and replaces the demo actions with calls into
 * Scripts/tauri_bridge.py, which in turn reuses ArtController unchanged.
 */
(function () {
  'use strict';

  const tauri = window.__TAURI__ || null;
  const invoke = tauri && tauri.core ? tauri.core.invoke : null;
  const appWindow = tauri && tauri.window && tauri.window.getCurrentWindow
    ? tauri.window.getCurrentWindow()
    : null;
  const dialog = tauri && tauri.dialog ? tauri.dialog : null;
  const isTauri = typeof invoke === 'function';

  // Keep the DOM resize handler as the single source of truth.  Tauri also
  // emits an onResized IPC event; subscribing to both made every frame of a
  // drag cross the IPC bridge twice, which is noticeable at 165 Hz.
  let resizeSettleTimer = 0;
  const markWindowResizing = () => {
    document.documentElement.classList.add('art-resizing');
    clearTimeout(resizeSettleTimer);
    resizeSettleTimer = setTimeout(() => {
      document.documentElement.classList.remove('art-resizing');
    }, 180);
  };
  window.addEventListener('resize', markWindowResizing, { passive: true });

  // Tauri's undecorated resize helper runs inside the native modal sizing
  // loop.  WebView2's synchronous put_Bounds() then blocks that loop, so the
  // frame lags behind the cursor.  These DOM handles resize from pointer
  // events instead; the native border is disabled in tauri.conf.json.
  function setupManualWindowResize() {
    if (!appWindow || !tauri || !tauri.window) return;
    const layer = document.getElementById('art-resize-layer');
    if (!layer) return;
    const MIN_W = 900;
    const MIN_H = 560;
    let active = null;
    const handles = Array.from(layer.querySelectorAll('[data-resize]'));

    handles.forEach((handle) => {
      handle.addEventListener('pointerdown', async (event) => {
        if (event.button !== 0 || active) return;
        event.preventDefault();
        event.stopPropagation();
        const dir = handle.dataset.resize || '';
        let metrics = null;
        try {
          metrics = await invoke('window_metrics');
        } catch (error) {
          return;
        }
        const start = {
          id: event.pointerId,
          sx: event.screenX,
          sy: event.screenY,
          w: metrics.width,
          h: metrics.height,
          x: metrics.x,
          y: metrics.y
        };
        active = start;
        document.documentElement.classList.add('art-manual-resizing');
        try { handle.setPointerCapture(event.pointerId); } catch (error) { /* ignore */ }

        let frame = 0;
        let busy = false;
        let latest = null;

        const compute = (ev) => {
          const dx = ev.screenX - start.sx;
          const dy = ev.screenY - start.sy;
          let w = start.w;
          let h = start.h;
          let x = start.x;
          let y = start.y;
          if (dir.includes('e')) w = Math.max(MIN_W, start.w + dx);
          if (dir.includes('s')) h = Math.max(MIN_H, start.h + dy);
          if (dir.includes('w')) {
            w = Math.max(MIN_W, start.w - dx);
            x = start.x + (start.w - w);
          }
          if (dir.includes('n')) {
            h = Math.max(MIN_H, start.h - dy);
            y = start.y + (start.h - h);
          }
          return { x, y, w, h };
        };

        const flush = async () => {
          frame = 0;
          if (!active || !latest || busy) return;
          const target = latest;
          latest = null;
          busy = true;
          try {
            await invoke('resize_window', {
              width: target.w,
              height: target.h,
              x: dir.includes('w') || dir.includes('n') ? target.x : null,
              y: dir.includes('w') || dir.includes('n') ? target.y : null
            });
          } catch (error) {
            /* size constraints may reject a step; keep the drag alive */
          } finally {
            busy = false;
            if (latest && active) frame = requestAnimationFrame(flush);
          }
        };

        const onMove = (ev) => {
          if (!active || ev.pointerId !== start.id) return;
          latest = compute(ev);
          if (!frame && !busy) frame = requestAnimationFrame(flush);
        };

        const finish = (ev) => {
          if (!active || ev.pointerId !== start.id) return;
          const target = latest;
          active = null;
          document.documentElement.classList.remove('art-manual-resizing');
          if (target) {
            invoke('resize_window', {
              width: target.w,
              height: target.h,
              x: dir.includes('w') || dir.includes('n') ? target.x : null,
              y: dir.includes('w') || dir.includes('n') ? target.y : null
            }).catch(() => {});
          }
          try { handle.releasePointerCapture(event.pointerId); } catch (error) { /* ignore */ }
          handle.removeEventListener('pointermove', onMove);
          handle.removeEventListener('pointerup', finish);
          handle.removeEventListener('pointercancel', finish);
        };

        handle.addEventListener('pointermove', onMove);
        handle.addEventListener('pointerup', finish);
        handle.addEventListener('pointercancel', finish);
      });
    });
  }

  const STATE_NAMES = {
    new: '可用',
    incomplete: '未初始化',
    unsupported: '旧版布局',
    invalid: '无效',
    empty: '空工程'
  };

  const FORMAT_NAMES = {
    boot: 'BOOT',
    ext: 'EXT4',
    ext4: 'EXT4',
    erofs: 'EROFS',
    payload: 'PAYLOAD',
    super: 'SUPER',
    sparse: 'SPARSE',
    raw: 'RAW',
    zip: 'ZIP',
    dat: 'DAT',
    'dat.br': 'DAT.BR',
    br: 'DAT.BR',
    win: 'WIN',
    img: 'IMG'
  };

  let pendingExtract = null;
  let pendingRepack = [];
  let pendingSuper = [];
  let taskRunning = false;

  window.artInvoke = (action, params = {}) => {
    if (!isTauri) {
      return Promise.reject(new Error('当前是浏览器预览模式，没有本地 ArtController 后端'));
    }
    return invoke('art_call', { action, params });
  };
  window.artStartJob = (operation, jobParams = {}) => {
    if (!isTauri) return Promise.reject(new Error('当前是浏览器预览模式'));
    return invoke('start_job', { operation, jobParams });
  };
  window.artCancelJob = () => {
    if (!isTauri) return Promise.reject(new Error('当前是浏览器预览模式'));
    return invoke('cancel_job');
  };
  window.artOpenPath = (path) => {
    if (!isTauri) return Promise.reject(new Error('当前是浏览器预览模式'));
    return invoke('open_local_path', { path });
  };

  function escapeHtml(value) {
    return String(value == null ? '' : value)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  function formatBytes(value) {
    const number = Number(value);
    if (!Number.isFinite(number) || number < 0) return '—';
    const units = ['B', 'KB', 'MB', 'GB', 'TB'];
    let size = number;
    let unit = 0;
    while (size >= 1024 && unit < units.length - 1) {
      size /= 1024;
      unit += 1;
    }
    const digits = size >= 100 || unit === 0 ? 0 : size >= 10 ? 1 : 2;
    return `${size.toFixed(digits)} ${units[unit]}`;
  }

  function formatName(value, name = '') {
    const key = String(value || '').toLowerCase();
    if (FORMAT_NAMES[key]) return FORMAT_NAMES[key];
    const lower = String(name || '').toLowerCase();
    if (lower.endsWith('.dat.br')) return 'DAT.BR';
    if (lower.endsWith('.dat')) return 'DAT';
    if (lower.endsWith('.img')) return 'IMG';
    if (lower.endsWith('.zip')) return 'ZIP';
    return key ? key.toUpperCase() : 'RAW';
  }

  function projectPath(name) {
    const project = state.projects.find((item) => item.name === name);
    return project && project.path ? project.path : '';
  }

  function resolveProjectPath(value) {
    const raw = String(value || '').trim();
    if (!raw) return raw;
    if (/^[A-Za-z]:[\\/]/.test(raw) || raw.startsWith('\\\\') || raw.startsWith('/')) {
      return raw;
    }
    const base = projectPath(state.currentProject);
    return base ? `${base}\\${raw.replace(/^[\\/]+/, '')}` : raw;
  }

  function normalizeProject(item) {
    return {
      name: item.name,
      path: item.path || '',
      state: item.state || '',
      status: STATE_NAMES[item.state] || item.state || '—',
      input_count: Number(item.input_count) || 0,
      workspace_count: Number(item.workspace_count) || 0,
      output_count: Number(item.output_count) || 0,
      inputs: [],
      parts: [],
      supers: []
    };
  }

  function normalizeInput(item, previous) {
    return {
      id: item.name,
      name: item.name,
      path: item.path || '',
      format: formatName(item.format, item.name),
      size: formatBytes(item.size),
      selected: previous ? !!previous.selected : false,
      partitions: item.partitions || []
    };
  }

  function normalizePart(item, previous) {
    return {
      id: item.name,
      name: item.name,
      path: item.path || '',
      fs: formatName(item.format, item.name),
      modified: '—',
      size: '—',
      selected: previous ? !!previous.selected : false
    };
  }

  function normalizeSuper(item, source, previous) {
    return {
      id: `${source}:${item.name}`,
      name: item.name,
      path: item.path || '',
      source,
      format: formatName(item.format, item.name),
      size: formatBytes(item.size),
      selected: previous ? !!previous.selected : false
    };
  }

  function isSuperCandidate(item) {
    const format = String(item.format || '').toLowerCase();
    const name = String(item.name || '').toLowerCase();
    if (format === 'boot' || format === 'payload' || format === 'zip' || format === 'dat' || format === 'dat.br' || format === 'win') {
      return false;
    }
    return name.endsWith('.img') || ['img', 'sparse', 'raw', 'super', 'erofs', 'ext', 'ext4'].includes(format);
  }

  function mergeSupers(p, inputs, outputs) {
    const previous = new Map((p.supers || []).map((item) => [item.path, item]));
    const result = [];
    const seen = new Set();
    for (const item of outputs || []) {
      if (!isSuperCandidate(item)) continue;
      const normalized = normalizeSuper(item, 'OUT', previous.get(item.path));
      if (seen.has(normalized.path)) continue;
      seen.add(normalized.path);
      result.push(normalized);
    }
    for (const item of inputs || []) {
      if (!isSuperCandidate(item)) continue;
      const normalized = normalizeSuper(item, 'INPUT', previous.get(item.path));
      if (seen.has(normalized.path)) continue;
      seen.add(normalized.path);
      result.push(normalized);
    }
    return result;
  }

  async function loadSnapshot(name) {
    const project = state.projects.find((item) => item.name === name);
    if (!project) return;
    const previousInputs = new Map((project.inputs || []).map((item) => [item.name, item]));
    const previousParts = new Map((project.parts || []).map((item) => [item.name, item]));
    const snapshot = await artInvoke('project_snapshot', { project: name });
    const inputs = snapshot.inputs || [];
    project.inputs = inputs.map((item) => normalizeInput(item, previousInputs.get(item.path || item.name)));
    project.parts = (snapshot.partitions || []).map((item) => normalizePart(item, previousParts.get(item.name)));
    project.supers = mergeSupers(project, inputs, snapshot.outputs || []);
    project.input_count = project.inputs.length;
    project.workspace_count = project.parts.length;
    project.output_count = (snapshot.outputs || []).length;
    renderAll();
  }

  async function refreshProjects(preferredName) {
    const list = await artInvoke('list_projects');
    state.projects = (list || []).map(normalizeProject);
    if (preferredName && state.projects.some((item) => item.name === preferredName)) {
      state.currentProject = preferredName;
    } else if (!state.projects.some((item) => item.name === state.currentProject)) {
      state.currentProject = state.projects.length ? state.projects[0].name : '';
    }
    renderAll();
    if (state.currentProject) {
      try {
        await loadSnapshot(state.currentProject);
      } catch (error) {
        appendLog('[工程] 读取 ' + state.currentProject + ' 失败: ' + error, 'text-amber-400');
      }
    }
  }

  function applyTheme(theme) {
    const dark = theme === 'dark';
    document.documentElement.classList.toggle('dark', dark);
    document.documentElement.classList.toggle('light', !dark);
    const button = document.getElementById('btn-theme-toggle');
    if (button) button.title = dark ? '切换到浅色主题' : '切换到深色主题';
    if (isTauri) {
      invoke('set_window_theme', { theme }).catch(() => {});
    }
  }

  function beginTask(title) {
    taskRunning = true;
    setConsoleExpanded(true);
    const badge = document.getElementById('console-status-badge');
    badge.textContent = '运行中: ' + title;
    badge.className = 'px-2 py-0.5 rounded-full text-[10px] bg-sky-500/20 text-sky-300';
    document.getElementById('console-progress-wrap').classList.remove('hidden');
    document.getElementById('console-progress-wrap').classList.add('flex');
    document.getElementById('btn-cancel-task').disabled = false;
    document.getElementById('header-task-dot').className = 'w-2 h-2 rounded-full bg-sky-400 animate-pulse';
    document.getElementById('header-task-text').textContent = '任务运行中';
    document.getElementById('console-progress-bar').style.width = '4%';
    appendLog(`>>> ${title}`, 'text-sky-400 font-semibold');
  }

  async function startJob(operation, params, title) {
    try {
      beginTask(title);
      await artStartJob(operation, params);
    } catch (error) {
      taskRunning = false;
      appendLog(`[启动失败] ${error}`, 'text-rose-400');
      finishTaskUI();
      showToast(String(error));
    }
  }

  function handleEvent(event) {
    const data = event || {};
    if (data.event === 'log' && data.message) {
      appendLog(String(data.message));
      return;
    }
    if (data.event === 'progress') {
      const current = Number(data.current) || 0;
      const total = Number(data.total) || 0;
      const percent = total > 0 ? Math.min(100, Math.round((current / total) * 100)) : 50;
      document.getElementById('console-progress-bar').style.width = percent + '%';
      if (data.message) appendLog(String(data.message), 'text-sky-300');
      return;
    }
    if (data.event === 'result') {
      const text = JSON.stringify(data.data, null, 2);
      appendLog('[结果] ' + (text.length > 1200 ? text.slice(0, 1200) + '…' : text), 'text-emerald-400');
      return;
    }
    if (data.event === 'error') {
      appendLog('失败: ' + (data.message || '未知错误'), 'text-rose-400');
      return;
    }
    if (data.event === 'finished') {
      appendLog(`[完成] 后台任务结束 (code=${data.code})`, data.code === 0 ? 'text-emerald-400' : 'text-rose-400');
      taskRunning = false;
      finishTaskUI();
      if (state.currentProject) {
        loadSnapshot(state.currentProject).catch((error) => appendLog('[刷新失败] ' + error, 'text-amber-400'));
      }
      refreshToolchain().catch(() => {});
    }
  }

  if (isTauri && tauri.event && tauri.event.listen) {
    tauri.event.listen('art-event', (event) => handleEvent(event.payload || {}));
  }

  async function refreshToolchain() {
    const summary = document.getElementById('toolchain-summary');
    try {
      const status = await artInvoke('toolchain_status');
      const capabilities = status.capabilities || {};
      const ready = Object.values(capabilities).filter(Boolean).length;
      const total = Object.keys(capabilities).length;
      const missing = status.missing || [];
      if (summary) {
        summary.textContent = `${status.label || status.mode || 'Native'} · ${ready}/${total} 项能力可用${missing.length ? ` · 缺少 ${missing.length} 个工具` : ''}`;
        summary.className = 'text-xs font-medium ' + (missing.length ? 'text-amber-600 dark:text-amber-400' : 'text-emerald-600 dark:text-emerald-400');
      }
      const badge = document.getElementById('sidebar-backend-badge');
      if (badge) badge.textContent = String(status.mode || 'native').toLowerCase() === 'wsl' ? 'WSL' : 'Native';
      updateToolchainRows(capabilities);
      return status;
    } catch (error) {
      if (summary) {
        summary.textContent = '● 工具链检测失败：' + error;
        summary.className = 'text-xs font-medium text-rose-500';
      }
      return null;
    }
  }

  function setCliSelect(id, value) {
    const select = document.getElementById(id);
    if (!select) return;
    const normalized = value == null ? '' : String(value);
    if (normalized && !Array.from(select.options).some((option) => option.value === normalized)) {
      const option = document.createElement('option');
      option.value = normalized;
      option.textContent = normalized;
      select.appendChild(option);
    }
    select.value = normalized;
  }

  async function loadCliSettings() {
    const status = document.getElementById('cli-save-status');
    if (!isTauri) {
      if (status) status.textContent = '预览模式：未连接本地后端';
      return;
    }
    try {
      const settings = await artInvoke('get_settings');
      setCliSelect('cli-repack-fs', settings.REPACK_EROFS_IMG);
      setCliSelect('cli-repack-sparse', settings.REPACK_SPARSE_IMG);
      setCliSelect('cli-repack-rw', settings.REPACK_TO_RW);
      setCliSelect('cli-resize-erofsimg', settings.RESIZE_EROFSIMG);
      setCliSelect('cli-erofs-level', settings.EROFS_LEVEL);
      setCliSelect('cli-resize-img', settings.RESIZE_IMG);
      setCliSelect('cli-erofs-old-kernel', settings.EROFS_OLD_KERNEL);
      setCliSelect('cli-super-size', settings.SUPER_SIZE);
      setCliSelect('cli-super-group', settings.GROUP_NAME);
      setCliSelect('cli-brotli-level', settings.REPACK_BR_LEVEL);
      setCliSelect('cli-dat-split', settings.UNPACK_SPLIT_DAT);
      setCliSelect('cli-utc', settings.UTC);
      setCliSelect('cli-boot-skip', settings.BOOT_SKIP_RAMDISK);
      if (status) status.textContent = '已从 settings.json 读取';
    } catch (error) {
      if (status) status.textContent = '读取设置失败：' + error;
    }
  }

  window.loadCliSettings = loadCliSettings;
  window.saveCliSettings = async function () {
    const status = document.getElementById('cli-save-status');
    if (!isTauri) {
      if (status) status.textContent = '预览模式：未连接本地后端';
      showToast('预览模式不会写入 settings.json');
      return;
    }
    const value = (id) => document.getElementById(id).value;
    const updates = {
      REPACK_EROFS_IMG: value('cli-repack-fs'),
      REPACK_SPARSE_IMG: value('cli-repack-sparse'),
      REPACK_TO_RW: value('cli-repack-rw'),
      RESIZE_EROFSIMG: value('cli-resize-erofsimg'),
      EROFS_LEVEL: value('cli-erofs-level'),
      RESIZE_IMG: value('cli-resize-img'),
      EROFS_OLD_KERNEL: value('cli-erofs-old-kernel'),
      SUPER_SIZE: value('cli-super-size'),
      GROUP_NAME: value('cli-super-group'),
      REPACK_BR_LEVEL: value('cli-brotli-level'),
      UNPACK_SPLIT_DAT: value('cli-dat-split'),
      UTC: value('cli-utc'),
      BOOT_SKIP_RAMDISK: value('cli-boot-skip')
    };
    try {
      await artInvoke('update_settings', { updates });
      if (status) status.textContent = '已保存并同步到后端';
      showToast('CLI 高级参数已写入 settings.json');
    } catch (error) {
      if (status) status.textContent = '保存失败：' + error;
      toastError('保存 CLI 设置失败：', error);
    }
  };

  function setRowStatus(rowId, ok, detail) {
    const row = document.getElementById(rowId);
    if (!row) return;
    const cell = row.children[1];
    if (!cell) return;
    const label = ok ? (detail || '可用') : '不可用';
    const cls = ok
      ? 'px-2.5 py-0.5 rounded-full bg-emerald-500/15 text-emerald-700 dark:text-emerald-300'
      : 'px-2.5 py-0.5 rounded-full bg-rose-500/15 text-rose-600 dark:text-rose-300';
    cell.innerHTML = `<span class="${cls}">${escapeHtml(label)}</span>`;
  }

  function updateToolchainRows(capabilities) {
    setRowStatus('tc-row-ext4', capabilities['EXT4 提取'] && capabilities['EXT4 回包']);
    setRowStatus('tc-row-erofs', capabilities['EROFS 提取'] && capabilities['EROFS 回包']);
    setRowStatus('tc-row-super', capabilities['super 合成']);
    setRowStatus('tc-row-avb', capabilities['AVB 操作'], '内置');
    setRowStatus('tc-row-ota', capabilities['OTA 签名'], '按需');
  }

  async function pickFiles(options) {
    if (!dialog || !dialog.open) throw new Error('当前环境没有文件选择器');
    return dialog.open(options);
  }

  function toastError(prefix, error) {
    const text = error && error.message ? error.message : String(error || '未知错误');
    showToast(prefix + text);
    appendLog(`[${prefix}] ${text}`, 'text-rose-400');
  }

  window.createNewProject = async function () {
    const input = document.getElementById('input-new-proj-name');
    const name = input.value.trim();
    if (!name) return showToast('请输入工程名称');
    try {
      const created = await artInvoke('create_project', { name });
      input.value = '';
      closeModal('modal-new-project');
      await refreshProjects(created.name);
      switchPage('images');
      showToast('已创建工程 ' + created.name);
    } catch (error) {
      toastError('创建失败：', error);
    }
  };

  window.deleteProject = async function (name) {
    if (!window.confirm(`确定删除工程 ${name} 吗？`)) return;
    try {
      const result = await artInvoke('delete_project', { project: name });
      await refreshProjects();
      showToast(result && result.preserved ? '工程目录非空，已保留文件' : '已删除工程 ' + name);
    } catch (error) {
      toastError('删除失败：', error);
    }
  };

  window.openProject = async function (name) {
    state.currentProject = name;
    switchPage('images');
    renderAll();
    try {
      await loadSnapshot(name);
      showToast('已切换至工程 ' + name);
    } catch (error) {
      toastError('读取工程失败：', error);
    }
  };

  window.openProjectDir = async function (name) {
    const path = projectPath(name);
    if (!path) return showToast('工程目录不存在');
    try {
      await artOpenPath(path);
    } catch (error) {
      toastError('打开目录失败：', error);
    }
  };

  window.simulateImport = async function (kind) {
    if (!state.currentProject) return showToast('请先新建或选择一个工程');
    try {
      const picked = await pickFiles(kind === 'rom'
        ? { multiple: false, filters: [{ name: 'ROM ZIP', extensions: ['zip'] }] }
        : { multiple: true, filters: [{ name: '镜像与 ROM 文件', extensions: ['img', 'bin', 'zip', 'dat', 'br', 'win', '001', 'list', 'patch'] }] });
      if (!picked) return;
      const sources = Array.isArray(picked) ? picked : [picked];
      const imported = kind === 'rom'
        ? await artInvoke('import_rom_archive', { project: state.currentProject, source: sources[0] })
        : await artInvoke('import_inputs', { project: state.currentProject, sources });
      await loadSnapshot(state.currentProject);
      showToast(`已导入 ${Array.isArray(imported) ? imported.length : 1} 个文件`);
    } catch (error) {
      toastError('导入失败：', error);
    }
  };

  async function startExtract(paths, deep) {
    if (!state.currentProject) return showToast('请先新建或选择一个工程');
    if (!paths.length) return showToast('请先勾选要提取的文件');
    await startJob('extract', {
      project: state.currentProject,
      sources: paths,
      deep: !!deep
    }, `解包 ${paths.length} 项输入`);
  }

  window.quickExtract = async function (name, format) {
    const item = (getProj().inputs || []).find((entry) => entry.name === name);
    if (!item) return showToast('找不到该输入文件');
    const upper = String(format || '').toUpperCase();
    if (upper !== 'PAYLOAD' && upper !== 'SUPER') {
      return startExtract([item.path], document.getElementById('chk-unpack-nested').checked);
    }
    try {
      const parts = upper === 'PAYLOAD'
        ? await artInvoke('payload_partitions', { project: state.currentProject, source: item.path })
        : await artInvoke('super_partitions', { project: state.currentProject, source: item.path });
      const names = (parts || []).map((part) => typeof part === 'string' ? part : part.name).filter(Boolean);
      if (!names.length) return showToast('没有检测到可提取的逻辑分区');
      pendingExtract = { source: item.path, mode: upper === 'PAYLOAD' ? 'payload_partitions' : 'super_partitions' };
      document.getElementById('part-modal-title').textContent = `选择 ${name} 中要提取的逻辑分区`;
      document.getElementById('part-picker-list').innerHTML = names.map((part) => `
        <label class="flex items-center justify-between px-3.5 py-2 hover:bg-white/40 dark:hover:bg-white/5 cursor-pointer">
          <span class="flex items-center gap-2"><input type="checkbox" checked value="${escapeHtml(part)}" class="part-check rounded text-blue-600" /> <span class="font-mono font-medium">${escapeHtml(part)}</span></span>
          <span class="text-slate-500 dark:text-slate-400">逻辑分区</span>
        </label>
      `).join('');
      openModal('modal-partitions');
    } catch (error) {
      toastError('读取分区失败：', error);
    }
  };

  window.confirmPartitionExtract = async function () {
    if (!pendingExtract) return;
    const selected = Array.from(document.querySelectorAll('.part-check:checked')).map((input) => input.value);
    closeModal('modal-partitions');
    if (!selected.length) return showToast('请至少选择一个分区');
    const context = pendingExtract;
    pendingExtract = null;
    await startJob('extract', {
      project: state.currentProject,
      sources: [context.source],
      deep: document.getElementById('chk-unpack-nested').checked,
      [context.mode]: selected
    }, `提取 ${selected.length} 个逻辑分区`);
  };

  window.extractSelectedInputs = async function () {
    const selected = (getProj().inputs || []).filter((item) => item.selected);
    if (!selected.length) return showToast('请先勾选要提取的输入文件');
    if (selected.length === 1 && ['PAYLOAD', 'SUPER'].includes(selected[0].format)) {
      return window.quickExtract(selected[0].name, selected[0].format);
    }
    await startExtract(selected.map((item) => item.path), document.getElementById('chk-unpack-nested').checked);
  };

  window.runBatchExtract = async function () {
    const type = document.getElementById('batch-type-select').value;
    const sets = {
      IMG: ['IMG', 'SPARSE', 'BOOT', 'EROFS', 'EXT4', 'RAW'],
      PAYLOAD: ['PAYLOAD'],
      DAT: ['DAT'],
      BR: ['DAT.BR'],
      WIN: ['WIN'],
      SUPER: ['SUPER']
    };
    const wanted = sets[type] || [];
    const matches = (getProj().inputs || []).filter((item) => wanted.includes(item.format));
    if (!matches.length) return showToast('当前工程中没有匹配该类型的输入文件');
    await startExtract(matches.map((item) => item.path), document.getElementById('chk-unpack-nested').checked);
  };

  window.convertSelected = async function (target) {
    const selected = (getProj().inputs || []).filter((item) => item.selected);
    if (!selected.length) return showToast('请先勾选要转换的镜像');
    if (selected.length > 1) return showToast('转换一次只能选择一个镜像');
    await startJob('convert', {
      project: state.currentProject,
      source: selected[0].path,
      target
    }, `转换为 ${String(target).toUpperCase()}`);
  };

  window.repackSelectedParts = function () {
    const selected = (getProj().parts || []).filter((item) => item.selected);
    if (!selected.length) return showToast('请先勾选要回包的工作区分区');
    pendingRepack = selected.map((item) => item.name);
    document.getElementById('repack-modal-subtitle').textContent = `已选 ${selected.length} 个分区: ${selected.map((item) => item.name).join(', ')}`;
    document.getElementById('dlg-repack-fmt').value = document.getElementById('repack-format').value;
    document.getElementById('dlg-repack-sparse').checked = document.getElementById('chk-repack-sparse').checked;
    openModal('modal-repack-params');
  };

  function repackSizeMiB() {
    const mode = document.getElementById('dlg-repack-size-mode').value;
    if (mode === 'AUTO') return 'auto';
    if (mode === 'ORIGIN') return 'original';
    const value = Number(document.getElementById('dlg-repack-custom-size').value);
    if (!Number.isFinite(value) || value <= 0) throw new Error('请输入有效的自定义镜像大小');
    const unit = document.getElementById('dlg-repack-custom-unit').value;
    if (unit === 'GB') return String(Math.max(1, Math.round(value * 1024)));
    if (unit === 'MB') return String(Math.max(1, Math.round(value)));
    return String(Math.max(1, value / 1048576));
  }

  window.confirmRepackWithParams = async function () {
    if (!pendingRepack.length) return;
    let imageSize;
    try {
      imageSize = repackSizeMiB();
    } catch (error) {
      return showToast(error.message);
    }
    const format = document.getElementById('dlg-repack-fmt').value;
    const filesystem = document.getElementById('dlg-repack-fs').value;
    const compressor = document.getElementById('dlg-repack-erofs').value;
    const options = {
      target: format === 'DAT.BR' ? 'dat.br' : format === 'DAT' ? 'dat' : 'img',
      sparse: document.getElementById('dlg-repack-sparse').checked,
      filesystem: filesystem === 'AUTO' ? 'auto' : filesystem === 'EXT4' ? 'ext' : 'erofs',
      image_size: imageSize,
      erofs_compressor: compressor,
      erofs_level: compressor === 'LZ4HC' ? 9 : compressor === 'LZ4' ? 1 : 0,
      rw: document.getElementById('dlg-repack-rw').value === 'RW' ? '1' : '0',
      brotli_level: document.getElementById('dlg-repack-br').value,
      utc: document.getElementById('dlg-repack-utc').value,
      resize: document.getElementById('dlg-repack-resize').checked ? '1' : '0'
    };
    closeModal('modal-repack-params');
    if (pendingRepack.length === 1) {
      await startJob('repack', {
        project: state.currentProject,
        partition: pendingRepack[0],
        ...options
      }, `回包 ${pendingRepack[0]}`);
    } else {
      await startJob('repack_batch', {
        project: state.currentProject,
        partitions: pendingRepack,
        ...options
      }, `回包 ${pendingRepack.length} 个分区`);
    }
    pendingRepack = [];
  };

  window.buildSuper = function () {
    const selected = (getProj().supers || []).filter((item) => item.selected);
    if (!selected.length) return showToast('请先勾选参与合成的镜像');
    pendingSuper = selected;
    document.getElementById('super-modal-subtitle').textContent = `已选 ${selected.length} 个镜像: ${selected.map((item) => item.name).join(', ')}`;
    document.getElementById('dlg-super-type').value = document.getElementById('super-type').value;
    document.getElementById('dlg-super-sparse').checked = document.getElementById('chk-super-sparse').checked;
    openModal('modal-super-params');
  };

  function superSizeBytes() {
    const select = document.getElementById('dlg-super-size');
    if (select.value === 'AUTO') return null;
    if (select.value !== 'CUSTOM') return select.value;
    const value = Number(document.getElementById('dlg-super-custom-size').value);
    if (!Number.isFinite(value) || value <= 0) throw new Error('请输入有效的自定义 Super 大小');
    const unit = document.getElementById('dlg-super-custom-unit').value;
    if (unit === 'GB') return String(Math.round(value * 1024 * 1024 * 1024));
    if (unit === 'MB') return String(Math.round(value * 1024 * 1024));
    return String(Math.round(value));
  }

  window.confirmSuperWithParams = async function () {
    if (!pendingSuper.length) return;
    let size;
    try {
      size = superSizeBytes();
    } catch (error) {
      return showToast(error.message);
    }
    const type = { VAB: 2, AB: 1, A: 0 }[document.getElementById('dlg-super-type').value] || 0;
    const group = document.getElementById('dlg-super-group').value;
    const sparse = document.getElementById('dlg-super-sparse').checked;
    const updates = { GROUP_NAME: group };
    if (size) updates.SUPER_SIZE = size;
    closeModal('modal-super-params');
    try {
      await artInvoke('update_settings', { updates });
    } catch (error) {
      appendLog('[设置] 保存 Super 参数失败: ' + error, 'text-amber-400');
    }
    await startJob('repack_super', {
      project: state.currentProject,
      sources: pendingSuper.map((item) => item.path),
      super_type: type,
      sparse
    }, `合成 super.img (${pendingSuper.length} 个镜像)`);
    pendingSuper = [];
  };

  window.saveBackend = async function () {
    const directory = document.getElementById('tool-dir').value.trim();
    const backend = document.getElementById('backend-mode').value;
    try {
      await artInvoke('configure_tools', { directory, backend });
      await refreshToolchain();
      showToast('运行后端已保存为 ' + (backend === 'wsl' ? 'WSL' : 'Native'));
    } catch (error) {
      toastError('保存后端失败：', error);
    }
  };

  window.pickToolDir = async function () {
    try {
      const picked = await pickFiles({ directory: true, multiple: false });
      if (picked) document.getElementById('tool-dir').value = Array.isArray(picked) ? picked[0] : picked;
    } catch (error) {
      toastError('选择目录失败：', error);
    }
  };

  window.bootstrapTools = async function () {
    beginTask('自动检测并补齐 Windows 工具链');
    try {
      const result = await artInvoke('bootstrap_tools');
      appendLog('[工具链] ' + JSON.stringify(result), 'text-emerald-400');
      await refreshToolchain();
      finishTaskUI();
      showToast('工具链检查完成');
    } catch (error) {
      appendLog('[工具链] 补齐失败: ' + error, 'text-rose-400');
      finishTaskUI();
      showToast('工具链补齐失败');
    }
  };

  window.pickAvbImage = async function () {
    try {
      const picked = await pickFiles({ multiple: false, filters: [{ name: '镜像文件', extensions: ['img', 'bin'] }] });
      if (picked) document.getElementById('avb-img-path').value = Array.isArray(picked) ? picked[0] : picked;
    } catch (error) {
      toastError('选择镜像失败：', error);
    }
  };

  window.runAvbAction = async function (action) {
    const input = document.getElementById('avb-img-path');
    const image = resolveProjectPath(input.value);
    if (!image) return showToast('请输入镜像路径');
    const out = document.getElementById('avb-out');
    out.textContent = `[avbtool] ${action} ${image} ...`;
    beginTask(`AVB ${action}`);
    try {
      let result;
      if (action === 'info') result = await artInvoke('avb_info', { image });
      else if (action === 'verify') result = await artInvoke('avb_verify', { image });
      else if (action === 'erase') result = await artInvoke('avb_erase_footer', { image });
      else if (action === 'add') {
        result = await artInvoke('avb_add_footer', {
          image,
          kind: document.getElementById('avb-kind').value
        });
      } else {
        throw new Error('未知 AVB 操作');
      }
      out.textContent = typeof result === 'string' ? result : JSON.stringify(result, null, 2);
      appendLog(`[AVB] ${action} 完成`, 'text-emerald-400');
      finishTaskUI();
      if (state.currentProject) loadSnapshot(state.currentProject).catch(() => {});
    } catch (error) {
      out.textContent = `[失败] ${error}`;
      appendLog(`[AVB] ${action} 失败: ${error}`, 'text-rose-400');
      finishTaskUI();
      showToast('AVB 操作失败');
    }
  };

  window.copyMcpConfig = async function () {
    const text = document.getElementById('mcp-json').textContent;
    try {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        await navigator.clipboard.writeText(text);
      } else {
        const area = document.createElement('textarea');
        area.value = text;
        document.body.appendChild(area);
        area.select();
        document.execCommand('copy');
        document.body.removeChild(area);
      }
      showToast('已复制 MCP 配置 JSON');
    } catch (error) {
      showToast('复制失败，请手动选择文本');
    }
  };

  window.runSimulatedTask = function (title) {
    appendLog(`[未接入] ${title}`, 'text-amber-400');
    showToast(`${title}：该功能尚未接入 Tauri 后端`);
  };

  document.getElementById('btn-theme-toggle').addEventListener('click', () => {
    const theme = document.documentElement.classList.contains('dark') ? 'dark' : 'light';
    artInvoke('save_theme', { theme }).catch(() => {});
  });

  document.getElementById('btn-cancel-task').addEventListener('click', async () => {
    if (!isTauri) return;
    try {
      await artCancelJob();
      appendLog('[已取消] 已请求终止后台任务', 'text-rose-400');
    } catch (error) {
      appendLog('[取消失败] ' + error, 'text-rose-400');
    }
  });

  // WebView2 treats two-finger touchpad gestures as page panning by default.
  // Keep vertical scrolling inside the content viewport only; never let the
  // whole render surface move sideways or rubber-band.
  document.addEventListener('wheel', (event) => {
    const scroller = event.target.closest && event.target.closest('#page-container, .overflow-auto, .overflow-y-auto');
    if (event.ctrlKey || Math.abs(event.deltaX) > Math.abs(event.deltaY)) {
      event.preventDefault();
      return;
    }
    if (!scroller) event.preventDefault();
  }, { passive: false });

  document.addEventListener('keydown', (event) => {
    if ((event.ctrlKey || event.metaKey) && ['+', '-', '=', '0'].includes(event.key)) {
      event.preventDefault();
    }
  });

  document.getElementById('global-project-select').addEventListener('change', async (event) => {
    const name = event.target.value;
    if (!name) return;
    state.currentProject = name;
    renderAll();
    try {
      await loadSnapshot(name);
      showToast('已切换工程: ' + name);
    } catch (error) {
      toastError('切换工程失败：', error);
    }
  });

  if (appWindow) {
    document.querySelectorAll('header button[title]').forEach((button) => {
      if (button.title === '关闭') button.onclick = () => appWindow.close();
      if (button.title === '最小化') button.onclick = () => appWindow.minimize();
      if (button.title === '最大化') button.onclick = () => appWindow.toggleMaximize();
    });
    setupManualWindowResize();
  }

  const saveCliButton = document.getElementById('btn-save-cli');
  if (saveCliButton) saveCliButton.addEventListener('click', () => window.saveCliSettings());
  document.querySelectorAll('[data-tctab="cli"]').forEach((button) => {
    button.addEventListener('click', () => loadCliSettings());
  });

  async function boot() {
    if (!isTauri) {
      appendLog('[预览] 未检测到 Tauri，当前为静态界面预览，操作不会写入本地工程。', 'text-amber-400');
      return;
    }
    try {
      const meta = await artInvoke('meta');
      state.meta = meta;
      applyTheme(meta.theme || 'light');
      document.getElementById('mcp-json').textContent = JSON.stringify(meta.mcp_config || {}, null, 2);
      appendLog(`[A.R.T] 已连接 ${meta.root} · v${meta.version}`, 'text-emerald-400');
      await refreshProjects();
      await refreshToolchain();
      await loadCliSettings();
      if (state.currentProject) {
        showToast('已连接 ArtController 后端');
      } else {
        showToast('还没有工程，点击「新建工程」开始');
      }
    } catch (error) {
      appendLog('[Tauri Bridge] ' + error, 'text-rose-400');
      state.projects = [];
      state.currentProject = '';
      renderAll();
      showToast('连接本地后端失败');
    }
  }

  boot();
})();
