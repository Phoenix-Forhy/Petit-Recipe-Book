/* =========================================================
   烹饪选择界面扫描：调后端 cook 扫描，按菜名匹配数据库，
   把「待掌握」标记进图鉴（已知未解锁），其余三类标为已解锁。
   ========================================================= */
(function () {
  const T = window.__TAURI__;
  const isApp = !!(T && T.core && T.core.invoke);

  // 只扫这三类；分母用于校验扫描完整性
  const SCAN_CATS = ['简单', '招牌', '宴客'];
  const DENOM = { '简单': 44, '招牌': 43, '宴客': 32 };

  let lastScan = null;   // 后端 CookOut
  let matched = null;    // { cat: [{name, id, raw}] }
  let busy = false;

  const $ = id => document.getElementById(id);
  const bar = $('scan-bar'), log = $('scan-log'), res = $('scan-res'), st = $('scan-st');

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

  /* ---------- 名称匹配（OCR 错字容错） ---------- */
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
      const cur = [i];
      for (let j = 1; j <= n; j++) {
        cur[j] = Math.min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (a[i - 1] === b[j - 1] ? 0 : 1));
      }
      prev = cur;
    }
    return prev[n];
  }
  /** 在指定分类内把一个 OCR 名字匹配到菜谱；used 防止同一道菜被匹配两次 */
  function matchInCat(rawName, cat, used) {
    const pool = DB.recipes.filter(r => r.cat === cat && !used.has(r.id));
    if (!pool.length) return null;
    const q = norm(rawName);
    let hit = pool.find(r => norm(r.name) === q);
    if (hit) return hit;
    hit = pool.find(r => (r.alias || []).some(a => norm(a) === q));
    if (hit) return hit;
    let best = null, bestD = 99;
    pool.forEach(r => {
      [r.name].concat(r.alias || []).forEach(c => {
        const d = lev(q, norm(c));
        if (d < bestD) { bestD = d; best = r; }
      });
    });
    return bestD <= 2 ? best : null;
  }

  /** 按分类消费后端读到的名字，产出可核对的匹配表。
   *  后端 per_cat[].dish_names（待掌握）与 learned_names（已掌握）都带分类归属，
   *  按类匹配从根本上避免跨类串味。两套名单分开匹配、各自去重。 */
  function matchNames(names, cat, unmatched) {
    const items = [];
    const used = new Set();
    names.forEach(raw => {
      const r = matchInCat(raw, cat, used);
      if (r) { used.add(r.id); items.push({ raw, id: r.id, name: r.name }); }
      else if (unmatched) unmatched.push(cat + ':' + raw);
    });
    return items;
  }
  function buildMatch(scan) {
    const out = {};
    const outLearned = {};
    const unmatched = [];
    SCAN_CATS.forEach(cat => {
      const pc = (scan.per_cat || []).find(c => c.cat === cat);
      out[cat] = matchNames((pc && pc.dish_names) ? pc.dish_names.slice() : [], cat, unmatched);
      outLearned[cat] = matchNames((pc && pc.learned_names) ? pc.learned_names.slice() : [], cat, unmatched);
    });
    out._learned = outLearned;
    out._unmatched = unmatched;
    return out;
  }

  /* ---------- 结果渲染 ---------- */
  function renderResult(scan) {
    if (!res) return;
    matched = buildMatch(scan);
    const perCat = scan.per_cat || [];
    const totalHit = SCAN_CATS.reduce((n, c) => n + matched[c].length, 0);
    const totalLearned = SCAN_CATS.reduce((n, c) => n + (matched._learned[c] || []).length, 0);
    const secs = ((scan.elapsed_ms || 0) / 1000).toFixed(1);

    let html = '<div class="row">' +
      '<span class="tag warn">待掌握 ' + totalHit + ' 道</span>' +
      '<span class="tag">已掌握 ' + totalLearned + ' 道</span>' +
      perCat.map(c => '<span class="tag">' + c.cat + ' ' + c.names + '</span>').join('') +
      '<span class="tag">' + scan.clicks + ' 次点击 · ' + secs + 's</span>' +
      '</div>' +
      '<div class="row"><span class="hint">只标记烹饪界面里实际出现的菜；未解锁或无菜谱的菜（未出现）保持原状。</span></div>';

    if (scan.warnings && scan.warnings.length) {
      html += '<ul class="warnlist">' + scan.warnings.map(x => '<li>' + esc(x) + '</li>').join('') + '</ul>';
    }
    SCAN_CATS.forEach(cat => {
      const items = matched[cat];
      const fix = items.filter(x => x.raw !== x.name);
      html += '<div class="scan-cat">' + esc(cat) + ' · 待掌握 ' + items.length + ' 道' +
        (fix.length ? ' <span class="hint">（' + fix.length + ' 个 OCR 错字已自动校正）</span>' : '') + '</div>';
      html += '<div class="scan-names">' + items.map(x => {
        const tip = x.raw !== x.name ? ' title="OCR: ' + esc(x.raw) + '"' : '';
        return '<span class="scan-chip"' + tip + '>' + esc(x.name) + '</span>';
      }).join('') + '</div>';
    });
    if (matched._unmatched.length) {
      html += '<div class="row"><span class="tag warn">未匹配 ' + matched._unmatched.length + ' 个名字</span></div>';
      html += '<ul class="warnlist">' + matched._unmatched.map(x => '<li>' + esc(x) + '</li>').join('') + '</ul>';
    }

    html += '<div class="scan-b">' +
      '<button class="btn primary" id="cook-apply">应用到图鉴（' + totalHit + ' 待掌握 / ' + totalLearned + ' 已掌握）</button>' +
      '<button class="btn sm ghost" id="cook-buy">把这些食材放进采购计算器</button>' +
      '<button class="btn sm ghost" id="cook-diag">导出诊断</button>' +
      '</div>';

    res.style.display = 'block';
    res.innerHTML = html;
    $('cook-apply').addEventListener('click', applyScan);
    $('cook-buy').addEventListener('click', scanToCalc);
    $('cook-diag').addEventListener('click', () => {
      invoke('save_diag', { payload: JSON.stringify({ scan, matched, at: new Date().toISOString() }, null, 2) })
        .then(p => { setStatus('诊断已保存', 'ok'); toast('诊断文件：' + p); })
        .catch(e => toast(String(e)));
    });
  }

  /** 把扫描结果写进图鉴。
   *  只标记烹饪界面里「实际点开过」的菜：待掌握名单→已知未解锁，已掌握名单→已开。
   *  名单外的菜（未解锁菜谱 / 没有菜谱、根本不出现在烹饪界面）保持原状，绝不动。 */
  function applyScan() {
    if (!matched || !lastScan) return;
    const pendingIds = new Set();
    const learnedIds = new Set();
    SCAN_CATS.forEach(cat => {
      matched[cat].forEach(x => pendingIds.add(x.id));
      (matched._learned[cat] || []).forEach(x => {
        // 同一道菜若两边都被读到，以「待掌握」为准（更保守，避免漏采购）
        if (!pendingIds.has(x.id)) learnedIds.add(x.id);
      });
    });
    // 提示：某类两个名单都为空 = 该类可能没扫全
    const empty = SCAN_CATS.filter(c =>
      matched[c].length === 0 && (matched._learned[c] || []).length === 0);
    const applyOne = () => {
      let knownN = 0, openN = 0;
      pendingIds.forEach(id => {
        codex.set.delete(id); codex.known.delete(id);
        codex.known.add(id); knownN++;
      });
      learnedIds.forEach(id => {
        codex.set.delete(id); codex.known.delete(id);
        codex.set.add(id); openN++;
      });
      saveCodex(); renderCodex(); renderGrid(); updateHeaderStats();
      setStatus('已应用：' + knownN + ' 道待掌握 / ' + openN + ' 道已掌握（其余未出现的菜未改动）', 'ok');
      toast('已标记 ' + knownN + ' 道待掌握、' + openN + ' 道已掌握；未出现的菜保持原状');
    };
    if (empty.length) {
      askModal('扫描结果存疑',
        '分类 <b style="color:var(--wheat)">' + empty.join('、') + '</b> 一道菜都没读到，这类本次不作任何改动。如果确实扫完了可继续，否则建议重扫。',
        [{ t: '仍然应用', cls: 'primary', fn: applyOne }, { t: '取消', fn: () => {} }]);
    } else applyOne();
  }

  /** 把待掌握菜各按 1 次放进采购计算器 */
  function scanToCalc() {
    if (!matched) return;
    const ids = [];
    SCAN_CATS.forEach(cat => matched[cat].forEach(x => { if (!ids.includes(x.id)) ids.push(x.id); }));
    const fill = replace => {
      if (replace) { calc.sel.clear(); calc.assign = {}; }
      ids.forEach(id => {
        const cur = calc.sel.get(id) || 0;
        calc.sel.set(id, replace ? 1 : Math.max(cur, 1));
      });
      renderCalc(); switchView('calc');
      toast('已加入 ' + ids.length + ' 道待掌握菜（各 1 次）');
    };
    if (!calc.sel.size) return fill(true);
    askModal('放入采购计算器',
      '清单里已有 <b style="color:var(--wheat)">' + calc.sel.size + '</b> 道菜。这次要加入 <b style="color:var(--wheat)">' + ids.length + '</b> 道待掌握菜（各 1 次），怎么处理？',
      [{ t: '替换当前清单', cls: 'primary', fn: () => fill(true) }, { t: '追加', fn: () => fill(false) }]);
  }

  /** 采购计算器页的按钮：用当前图鉴里「已知未解锁」的菜（即上次扫描确认的待掌握菜） */
  function purchasePending() {
    const pending = DB.recipes.filter(r => cxState(r.id) === 1 && !r.noBuy);
    if (!pending.length) {
      return toast(lastScan ? '没有待掌握菜需要采购' : '还没有扫描结果，请先在「图鉴收集」页扫描图鉴掌握状态');
    }
    const fill = replace => {
      if (replace) { calc.sel.clear(); calc.assign = {}; }
      pending.forEach(r => {
        const cur = calc.sel.get(r.id) || 0;
        calc.sel.set(r.id, replace ? 1 : Math.max(cur, 1));
      });
      renderCalc(); switchView('calc');
      toast('已加入 ' + pending.length + ' 道待掌握菜（各 1 次）');
    };
    if (!calc.sel.size) return fill(true);
    askModal('放入采购计算器',
      '清单里已有 <b style="color:var(--wheat)">' + calc.sel.size + '</b> 道菜。这次要加入 <b style="color:var(--wheat)">' + pending.length + '</b> 道待掌握菜（各 1 次），怎么处理？',
      [{ t: '替换当前清单', cls: 'primary', fn: () => fill(true) }, { t: '追加', fn: () => fill(false) }]);
  }
  window.purchasePending = purchasePending;
  if ($('calc-scan-pending')) {
    $('calc-scan-pending').addEventListener('click', purchasePending);
  }

  /* ---------- 按钮 ---------- */
  function setBusy(v) {
    busy = v;
    if ($('scan-start')) $('scan-start').disabled = v;
    if ($('scan-stop')) $('scan-stop').disabled = !v;
    if ($('scan-preview')) $('scan-preview').disabled = v;
    if (bar) bar.style.display = v ? 'block' : 'none';
    if (bar) bar.classList.toggle('indet', v);
  }

  if ($('scan-start')) {
    $('scan-start').addEventListener('click', () => {
      if (!isApp) return toast('自动扫描只在桌面版可用');
      if (busy) return;
      setBusy(true);
      if (log) { log.innerHTML = ''; log.style.display = 'block'; }
      if (res) res.style.display = 'none';
      setStatus('扫描中…请勿切换窗口', 'warn');
      invoke('start_cook_scan').catch(e => { setBusy(false); setStatus('启动失败', 'bad'); toast(String(e)); });
    });
  }
  if ($('scan-stop')) {
    $('scan-stop').addEventListener('click', () => {
      invoke('cancel_scan').catch(() => {});
      setStatus('正在停止…', 'warn');
    });
  }
  if ($('scan-preview')) {
    $('scan-preview').addEventListener('click', () => {
      setStatus('抓帧中…');
      invoke('preview_frame').then(out => {
        if (!out.ok) { setStatus(out.message, 'bad'); return toast(out.message); }
        setStatus('抓到 ' + out.width + '×' + out.height, 'ok');
        openModal('<div class="modal-h">抓帧预览<span class="spacer"></span><button class="btn sm ghost" onclick="closeModal()">关闭</button></div>' +
          '<div class="modal-b"><img src="' + out.data + '" style="width:100%;border-radius:10px;border:1px solid var(--line)" alt="preview"></div>');
      }).catch(e => { setStatus('抓帧失败', 'bad'); toast(String(e)); });
    });
  }

  /* ---------- 事件 ---------- */
  if (isApp && T.event) {
    T.event.listen('cook://progress', e => {
      const p = e.payload || {};
      setStatus(p.stage || '扫描中', 'warn');
      const bits = [p.stage || ''];
      if (p.cells) bits.push('已读 <b>' + p.cells + '</b> 道');
      if (p.frame) bits.push('第 <b>' + p.frame + '</b> 帧');
      pushLog(bits.join(' · '));
    });
    T.event.listen('cook://done', e => {
      lastScan = e.payload;
      setBusy(false);
      setStatus('扫描完成 · ' + (lastScan.names || []).length + ' 道待掌握', 'ok');
      renderResult(lastScan);
    });
    T.event.listen('cook://error', e => {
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
  if (document.querySelector('nav')) {
    document.querySelector('nav').addEventListener('click', ev => {
      if (ev.target.closest('[data-view="codex"]') && isApp) {
        invoke('probe_game').then(p => {
          if (!p.found) return setStatus('未检测到游戏', 'warn');
          setStatus('已找到游戏 · ' + p.width + '×' + p.height, 'ok');
        }).catch(() => {});
      }
    });
  }

  if (isApp) {
    invoke('probe_game').then(p => {
      if (p.found) setStatus('已找到游戏 · ' + p.width + '×' + p.height, 'ok');
      else setStatus('未检测到游戏，先开游戏再来', 'warn');
    }).catch(() => {});
  }
})();
