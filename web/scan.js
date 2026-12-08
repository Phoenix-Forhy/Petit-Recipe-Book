/* =========================================================
   自动扫描：与 Rust 侧通信、映射表维护、结果应用
   ========================================================= */
(function () {
  const T = window.__TAURI__;
  const isApp = !!(T && T.core && T.core.invoke);
  const MAP_KEY = 'sbg_game_map_v1';

  let lastScan = null;
  let busy = false;

  const $ = id => document.getElementById(id);
  const bar = $('scan-bar'), barI = $('scan-bar-i'), log = $('scan-log'), res = $('scan-res'), st = $('scan-st');

  function invoke(cmd, args) {
    if (!isApp) return Promise.reject(new Error('自动扫描需要桌面版'));
    return T.core.invoke(cmd, args || {});
  }

  function setStatus(text, tone) {
    if (!st) return;
    st.textContent = text;
    st.style.color = tone === 'ok' ? 'var(--green)' : tone === 'warn' ? 'var(--wheat)' : tone === 'bad' ? '#e08a7a' : 'var(--muted)';
  }

  function pushLog(line) {
    if (!log) return;
    log.style.display = 'block';
    const div = document.createElement('div');
    div.innerHTML = line;
    log.appendChild(div);
    while (log.children.length > 40) log.removeChild(log.firstChild);
    log.scrollTop = log.scrollHeight;
  }

  /* ---------- 名称匹配 ---------- */
  function norm(s) {
    return String(s || '').replace(/[\s·・.,、]/g, '').replace(/[（(].*?[)）]/g, '').toLowerCase();
  }
  function lev(a, b) {
    if (a === b) return 0;
    const m = a.length, n = b.length;
    if (!m || !n) return m || n;
    let prev = new Array(n + 1);
    for (let j = 0; j <= n; j++) prev[j] = j;
    for (let i = 1; i <= m; i++) {
      let cur = [i];
      for (let j = 1; j <= n; j++) {
        cur[j] = Math.min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (a[i - 1] === b[j - 1] ? 0 : 1));
      }
      prev = cur;
    }
    return prev[n];
  }
  function matchRecipe(name, used) {
    const q = norm(name);
    if (!q) return null;
    const pool = DB.recipes.filter(r => !used || !used.has(r.id));
    let hit = pool.find(r => norm(r.name) === q);
    if (hit) return hit;
    hit = pool.find(r => (r.alias || []).some(a => norm(a) === q));
    if (hit) return hit;
    let best = null, bestD = 99;
    pool.forEach(r => {
      const cands = [r.name].concat(r.alias || []);
      cands.forEach(c => {
        const d = lev(q, norm(c));
        if (d < bestD) { bestD = d; best = r; }
      });
    });
    return bestD <= 2 ? best : null;
  }

  /* ---------- 映射表 ---------- */
  function loadMap() {
    try { return JSON.parse(store.get(MAP_KEY) || '{}'); } catch (e) { return {}; }
  }
  function saveMap(m) {
    if (!m || !Object.keys(m).length) store.del(MAP_KEY);
    else store.set(MAP_KEY, JSON.stringify(m));
  }

  function buildMapFromScan(scan) {
    const used = new Set();
    const map = {};
    scan.groups.forEach(g => {
      const arr = new Array(g.total).fill(null);
      g.cells.forEach(c => {
        if (!c.name) return;
        const r = matchRecipe(c.name, used);
        if (r) { arr[c.idx] = r.id; used.add(r.id); }
      });
      map[g.name] = arr;
    });
    return map;
  }

  /* ---------- 结果渲染 ---------- */
  function renderResult(scan) {
    if (!res) return;
    const groups = scan.groups || [];
    const cells = groups.reduce((n, g) => n + g.cells.length, 0);
    const unlocked = groups.reduce((n, g) => n + g.cells.filter(c => c.state === 2).length, 0);
    const known = groups.reduce((n, g) => n + g.cells.filter(c => c.state === 1).length, 0);
    const unknown = groups.reduce((n, g) => n + g.cells.filter(c => c.state === 0).length, 0);
    const totalCells = groups.reduce((n, g) => n + g.total, 0);
    const secs = ((scan.elapsed_ms || 0) / 1000).toFixed(1);

    let html = '<div class="row">' +
      '<span class="tag ok">已解锁 ' + unlocked + '</span>' +
      '<span class="tag warn">已知未解锁 ' + known + '</span>' +
      '<span class="tag">未知 ' + unknown + '</span>' +
      '<span class="tag">' + groups.length + ' 组 / ' + totalCells + ' 格</span>' +
      '<span class="tag">' + scan.frames + ' 屏 · ' + secs + 's</span>' +
      (scan.top_total ? '<span class="tag">游戏内计数 ' + scan.top_unlocked + '/' + scan.top_total + '</span>' : '') +
      '</div>';

    const low = [];
    groups.forEach(g => g.cells.forEach(c => { if (c.state === 2 && c.conf !== undefined && c.conf < 0.35) low.push(g.name + ' · ' + (c.name || ('#' + (c.idx + 1)))); }));
    if (low.length) {
      html += '<div class="row"><span class="tag warn">判定存疑 ' + low.length + '</span></div>';
      html += '<ul class="warnlist">' + low.slice(0, 8).map(x => '<li>' + esc(x) + '</li>').join('') +
        (low.length > 8 ? '<li>…另有 ' + (low.length - 8) + ' 条</li>' : '') + '</ul>';
    }
    if (scan.warnings && scan.warnings.length) {
      html += '<ul class="warnlist">' + scan.warnings.map(x => '<li>' + esc(x) + '</li>').join('') + '</ul>';
    }

    html += '<div class="scan-b">' +
      '<button class="btn primary" id="scan-apply">应用到图鉴（' + unlocked + ' 道已解锁）</button>' +
      '<button class="btn sm ghost" id="scan-remap">检查映射表</button>' +
      '<button class="btn sm ghost" id="scan-diag">导出诊断</button>' +
      '</div>';

    res.style.display = 'block';
    res.innerHTML = html;
    $('scan-apply').addEventListener('click', () => applyScan(scan));
    $('scan-remap').addEventListener('click', () => openMapModal(scan));
    $('scan-diag').addEventListener('click', () => {
      invoke('save_diag', { payload: JSON.stringify({ scan, map: loadMap(), at: new Date().toISOString() }, null, 2) })
        .then(p => { setStatus('诊断已保存', 'ok'); toast('诊断文件：' + p); })
        .catch(e => toast(String(e)));
    });
  }

  function applyScan(scan) {
    const map = loadMap();
    let a2 = 0, a1 = 0, a0 = 0, miss = 0;
    scan.groups.forEach(g => {
      const arr = map[g.name] || [];
      g.cells.forEach(c => {
        let id = arr[c.idx] || null;
        if (!id && c.name) {
          const r = matchRecipe(c.name, null);
          if (r) id = r.id;
        }
        if (!id) { miss++; return; }
        codex.set.delete(id);
        codex.known.delete(id);
        if (c.state === 2) { codex.set.add(id); a2++; }
        else if (c.state === 1) { codex.known.add(id); a1++; }
        else { a0++; }
      });
    });
    saveCodex();
    renderCodex(); renderGrid(); updateHeaderStats();
    setStatus('已应用 ' + a2 + ' 道已解锁', 'ok');
    toast('已应用：已解锁 ' + a2 + ' 道，已知未解锁 ' + a1 + ' 道' + (miss ? '，' + miss + ' 格没匹配到菜谱' : ''));
  }

  /* ---------- 映射表编辑 ---------- */
  function openMapModal(scan) {
    const map = Object.keys(loadMap()).length ? loadMap() : buildMapFromScan(scan);
    const groups = scan.groups;
    const opts = DB.recipes
      .slice()
      .sort((a, b) => String(a.id).localeCompare(String(b.id), 'zh'))
      .map(r => '<option value="' + esc(r.id) + '">' + esc(r.id + ' ' + r.name) + '</option>')
      .join('');

    let html = '<div class="hint" style="margin-bottom:10px">左列是游戏里的位置，右列选对应菜谱。识别到名称的已自动填好，<b style="color:var(--wheat)">黄框</b>表示没匹配上，需要手动选。</div>';
    groups.forEach(g => {
      const arr = map[g.name] || [];
      html += '<div class="mapgrp">' + esc(g.name) + ' · ' + g.total + ' 道</div>';
      html += '<table class="maptbl" data-group="' + esc(g.name) + '"><tbody>';
      for (let i = 0; i < g.total; i++) {
        const cell = g.cells.find(c => c.idx === i);
        const nm = cell && cell.name ? cell.name : '（未识别）';
        const cur = arr[i] || '';
        html += '<tr class="' + (cur ? '' : 'miss') + '"><td class="idx">#' + (i + 1) + '</td>' +
          '<td style="color:var(--dim);max-width:120px">' + esc(nm) + '</td>' +
          '<td><select data-idx="' + i + '"><option value="">— 不映射 —</option>' + opts + '</select></td></tr>';
      }
      html += '</tbody></table>';
    });

    openModal('<div class="modal-h">图鉴映射表<span class="spacer"></span><button class="btn sm ghost" onclick="closeModal()">关闭</button></div>' +
      '<div class="modal-b" style="max-height:62vh;overflow:auto">' + html + '</div>' +
      '<div class="modal-f"><button class="btn primary" id="map-save">保存映射表</button><span class="hint">保存后「应用」会按这份表把扫描结果写进图鉴</span></div>');

    document.querySelectorAll('.maptbl').forEach(tbl => {
      const gname = tbl.dataset.group;
      const arr = map[gname] || [];
      tbl.querySelectorAll('select').forEach(sel => {
        const i = +sel.dataset.idx;
        if (arr[i]) sel.value = arr[i];
        sel.addEventListener('change', () => {
          if (!map[gname]) map[gname] = new Array(groups.find(g => g.name === gname).total).fill(null);
          map[gname][i] = sel.value || null;
          sel.closest('tr').classList.toggle('miss', !sel.value);
        });
      });
    });

    $('map-save').addEventListener('click', () => {
      saveMap(map);
      closeModal();
      toast('映射表已保存');
      if (lastScan) renderResult(lastScan);
    });
  }

  /* ---------- 按钮 ---------- */
  function setBusy(v) {
    busy = v;
    $('scan-start').disabled = v;
    $('scan-stop').disabled = !v;
    $('scan-preview').disabled = v;
    $('scan-bar').style.display = v ? 'block' : 'none';
    if (bar) bar.classList.toggle('indet', v);
  }

  $('scan-start').addEventListener('click', () => {
    if (!isApp) return toast('自动扫描只在桌面版可用');
    if (busy) return;
    setBusy(true);
    log.innerHTML = '';
    log.style.display = 'block';
    res.style.display = 'none';
    setStatus('扫描中…', 'warn');
    invoke('start_scan').catch(e => { setBusy(false); setStatus('启动失败', 'bad'); toast(String(e)); });
  });

  $('scan-stop').addEventListener('click', () => {
    invoke('cancel_scan').catch(() => {});
    setStatus('正在停止…', 'warn');
  });

  $('scan-preview').addEventListener('click', () => {
    setStatus('抓帧中…');
    invoke('preview_frame').then(out => {
      if (!out.ok) { setStatus(out.message, 'bad'); return toast(out.message); }
      setStatus('抓到 ' + out.width + '×' + out.height, 'ok');
      openModal('<div class="modal-h">抓帧预览<span class="spacer"></span><button class="btn sm ghost" onclick="closeModal()">关闭</button></div>' +
        '<div class="modal-b"><img src="' + out.data + '" style="width:100%;border-radius:10px;border:1px solid var(--line)" alt="preview"></div>');
    }).catch(e => { setStatus('抓帧失败', 'bad'); toast(String(e)); });
  });

  $('scan-map').addEventListener('click', () => {
    const scan = lastScan;
    if (!scan) return toast('先扫描一次，或从「应用」旁边的按钮进入');
    openMapModal(scan);
  });

  /* ---------- 事件 ---------- */
  if (isApp && T.event) {
    T.event.listen('scan://progress', e => {
      const p = e.payload || {};
      setStatus(p.stage || '扫描中', 'warn');
      const bits = [p.stage || ''];
      if (p.groups) bits.push('<b>' + p.groups + '</b> 组');
      if (p.cells) bits.push('<b>' + p.cells + '</b> 道');
      if (p.frame) bits.push('第 <b>' + p.frame + '</b> 屏');
      pushLog(bits.join(' · '));
    });
    T.event.listen('scan://done', e => {
      lastScan = e.payload;
      setBusy(false);
      const g = (e.payload.groups || []).length;
      setStatus('扫描完成 · ' + g + ' 组', 'ok');
      renderResult(e.payload);
    });
    T.event.listen('scan://error', e => {
      setBusy(false);
      setStatus('扫描失败', 'bad');
      const msg = String(e.payload || '');
      pushLog('<span style="color:#e08a7a">' + esc(msg) + '</span>');
      toast(msg);
    });
  } else {
    setStatus('桌面版专属功能', 'warn');
  }

  /* 进入图鉴页时探一次游戏 */
  document.querySelector('nav').addEventListener('click', ev => {
    if (ev.target.closest('[data-view="codex"]') && isApp) {
      invoke('probe_game').then(p => {
        if (!p.found) return setStatus('未检测到游戏', 'warn');
        setStatus('已找到游戏 · ' + p.width + '×' + p.height, 'ok');
      }).catch(() => {});
    }
  });

  if (isApp) {
    invoke('probe_game').then(p => {
      if (p.found) setStatus('已找到游戏 · ' + p.width + '×' + p.height, 'ok');
      else setStatus('未检测到游戏，先开游戏再来', 'warn');
    }).catch(() => {});
  }

  // 首次使用若还没有映射表，扫描完成后自动弹一次
  const rawDone = T && T.event;
  if (rawDone) {
    T.event.listen('scan://done', () => {
      if (!Object.keys(loadMap()).length && lastScan) openMapModal(lastScan);
    });
  }
})();
