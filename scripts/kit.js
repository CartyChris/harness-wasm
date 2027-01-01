'use strict';
// Small browser helpers the Rust client calls through wasm-bindgen
// (crates/client/src/kit.rs). They live here because a few lines of plain
// script are far smaller than the same calls through web-sys. Classic script,
// no template literals; packed into dist/harness.html before the glue.
(function () {
  var kit = {};

  // ------------------------------------------------------------- sandbox
  // Code the model wrote only ever runs in an iframe with an opaque origin
  // (sandbox="allow-scripts", no allow-same-origin) and a policy that blocks
  // every network request. It cannot reach this page, its storage or the
  // access token; results come back as one message of plain text.
  var POLICY = "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' blob: data:; worker-src blob:; " +
    "style-src 'unsafe-inline' data:; img-src data: blob:; font-src data:; media-src data: blob:";
  var META = '<meta http-equiv="Content-Security-Policy" content="' + POLICY + '">';

  // Runs inside the sandbox (and inside its worker): collects console output.
  function capture(scope, out) {
    function show(v) {
      if (typeof v === 'string') return v;
      if (v instanceof Error) return v.name + ': ' + v.message;
      try { var s = JSON.stringify(v); return s === undefined ? String(v) : s; } catch (e) { return String(v); }
    }
    var names = ['log', 'info', 'warn', 'error', 'debug'];
    names.forEach(function (name) {
      scope.console[name] = function () {
        if (out.logs.length >= 100) return;
        var line = [].map.call(arguments, show).join(' ').slice(0, 1000);
        out.logs.push((name === 'warn' || name === 'error' ? name + ': ' : '') + line);
      };
    });
    return show;
  }

  function runCode(scope, code, files, done) {
    var out = { ok: true, value: '', logs: [], errors: [] };
    var show = capture(scope, out);
    function fail(e) { out.ok = false; out.errors.push(show(e).slice(0, 1000)); done(out); }
    try {
      var Async = Object.getPrototypeOf(async function () {}).constructor;
      new Async('files', code)(files).then(function (v) {
        if (v !== undefined) out.value = show(v).slice(0, 4000);
        done(out);
      }, fail);
    } catch (e) { fail(e); }
  }

  function escapeScript(s) { return s.replace(/<\/(script)/gi, '<\\/$1').replace(/<(?=!--)/g, '<\\'); }

  function inFrame(html, ms, late) {
    return new Promise(function (resolve) {
      var frame = document.createElement('iframe');
      frame.setAttribute('sandbox', 'allow-scripts');
      frame.setAttribute('aria-hidden', 'true');
      frame.tabIndex = -1;
      frame.style.cssText = 'position:fixed;left:-2000px;top:0;width:390px;height:780px;border:0;visibility:hidden';
      var timer;
      function finish(result) {
        clearTimeout(timer);
        window.removeEventListener('message', onMessage);
        frame.remove();
        resolve(JSON.stringify(result));
      }
      function onMessage(event) {
        if (event.source !== frame.contentWindow) return;
        if (event.data && event.data.harness === 1) finish(event.data.out);
      }
      window.addEventListener('message', onMessage);
      timer = setTimeout(function () {
        finish({ ok: false, value: '', logs: [], errors: [late], title: '', text: '' });
      }, ms);
      frame.srcdoc = html;
      document.body.appendChild(frame);
    });
  }

  kit.runJs = function (code, filesJson, ms) {
    var boot =
      '(' + function (capture, runCode, code, files, ms) {
        function done(out) { parent.postMessage({ harness: 1, out: out }, '*'); }
        // A worker can be stopped, so an endless loop ends at the limit
        // instead of freezing the app.
        var src = 'var capture=' + capture + ';(' + runCode + ')(self,' + JSON.stringify(code) + ',' + JSON.stringify(files) +
          ',function(o){postMessage(o)})';
        var started = false;
        try {
          var worker = new Worker(URL.createObjectURL(new Blob([src], { type: 'text/javascript' })));
          var timer = setTimeout(function () {
            worker.terminate();
            done({ ok: false, value: '', logs: [], errors: ['stopped after ' + ms / 1000 + ' s'] });
          }, ms);
          worker.onmessage = function (e) { clearTimeout(timer); worker.terminate(); done(e.data); };
          worker.onerror = function (e) {
            clearTimeout(timer);
            if (e.message) done({ ok: false, value: '', logs: [], errors: [String(e.message)] });
            else runCode(window, code, files, done); // workers are blocked here
          };
          started = true;
        } catch (e) { /* no workers here */ }
        if (!started) runCode(window, code, files, done);
      } + ')(' + capture + ',' + runCode + ',' + JSON.stringify(code) + ',' + filesJson + ',' + ms + ')';
    return inFrame('<!DOCTYPE html>' + META + '<scr' + 'ipt>' + escapeScript(boot) + '</scr' + 'ipt>', ms + 1500, 'the sandbox did not answer');
  };

  kit.checkPage = function (html, script, ms) {
    var boot =
      '(' + function (capture, script, ms) {
        var out = { ok: true, value: '', logs: [], errors: [], title: '', text: '' };
        var show = capture(window, out);
        function add(text) { out.ok = false; if (out.errors.length < 20) out.errors.push(String(text).slice(0, 500)); }
        window.addEventListener('error', function (e) {
          // Workspace scripts come in as data: addresses; name the file.
          var from = [].filter.call(document.querySelectorAll('script[data-file]'), function (s) { return s.src === e.filename; })[0];
          var file = from ? from.getAttribute('data-file') + ' ' : '';
          if (e.message) add(e.message + (e.lineno ? ' (' + file + 'line ' + e.lineno + ')' : ''));
          else if (e.target && e.target !== window) add('could not load ' + (e.target.src || e.target.href || e.target.tagName) + ' (the check runs without network)');
        }, true);
        window.addEventListener('unhandledrejection', function (e) { add('unhandled rejection: ' + show(e.reason)); });
        function finish() {
          out.title = document.title;
          out.text = ((document.body && (document.body.innerText || document.body.textContent)) || '').replace(/\s*\n\s*/g, '\n').trim().slice(0, 1500);
          parent.postMessage({ harness: 1, out: out }, '*');
        }
        setTimeout(function () {
          if (!script) { finish(); return; }
          try {
            var Async = Object.getPrototypeOf(async function () {}).constructor;
            new Async(script)().then(function (v) { if (v !== undefined) out.value = show(v).slice(0, 2000); setTimeout(finish, 150); },
              function (e) { add('script: ' + show(e)); finish(); });
          } catch (e) { add('script: ' + show(e)); finish(); }
        }, ms);
      } + ')(' + capture + ',' + JSON.stringify(script || '') + ',' + ms + ')';
    var head = META + '<scr' + 'ipt>' + escapeScript(boot) + '</scr' + 'ipt>';
    // First thing in the page, but after the doctype so it keeps standards mode.
    var at = /^\s*(<!doctype[^>]*>)?/i.exec(html)[0].length;
    return inFrame(html.slice(0, at) + head + html.slice(at), ms + 6000, 'the page did not answer; it may be stuck in a loop');
  };

  // ------------------------------------------------------------ pictures
  kit.shrinkImage = function (file, side, quality) {
    return new Promise(function (resolve, reject) {
      var url = URL.createObjectURL(file);
      var img = new Image();
      img.onload = function () {
        var k = Math.min(1, side / Math.max(img.naturalWidth, img.naturalHeight, 1));
        var canvas = document.createElement('canvas');
        canvas.width = Math.max(1, Math.round(img.naturalWidth * k));
        canvas.height = Math.max(1, Math.round(img.naturalHeight * k));
        var g = canvas.getContext('2d');
        g.fillStyle = '#fff';
        g.fillRect(0, 0, canvas.width, canvas.height);
        g.drawImage(img, 0, 0, canvas.width, canvas.height);
        URL.revokeObjectURL(url);
        resolve(canvas.toDataURL('image/jpeg', quality));
      };
      img.onerror = function () { URL.revokeObjectURL(url); reject('not a picture this browser can read'); };
      img.src = url;
    });
  };

  // Files out of a paste, a drop or a file input.
  kit.filesOf = function (event) {
    var from = event.clipboardData || event.dataTransfer || event.target;
    return from && from.files ? [].slice.call(from.files) : [];
  };

  kit.save = function (name, data, type) {
    var url = URL.createObjectURL(new Blob([data], { type: type }));
    var a = document.createElement('a');
    a.href = url;
    a.download = name;
    a.style.display = 'none';
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(function () { URL.revokeObjectURL(url); }, 4000);
  };

  // --------------------------------------------------------------- device
  kit.matches = function (query) { return !!window.matchMedia && window.matchMedia(query).matches; };
  kit.media = function (query, onChange) {
    if (!window.matchMedia) return false;
    var m = window.matchMedia(query);
    if (m.addEventListener) m.addEventListener('change', function () { onChange(m.matches); });
    return m.matches;
  };

  kit.frame = function (run) {
    // Animation frames stop in a hidden tab; the reply must not.
    if (document.hidden) setTimeout(run, 200);
    else requestAnimationFrame(run);
  };

  // --------------------------------------------------------- other windows
  // Each window tells the others which chats it saved.
  var channel = null;
  kit.listen = function (onSaved) {
    if (typeof BroadcastChannel !== 'function') return;
    channel = new BroadcastChannel('harness');
    channel.onmessage = function (e) { onSaved(String(e.data)); };
  };
  kit.tell = function (ids) { if (channel) channel.postMessage(ids); };

  var lock = null;
  var wantLock = false;
  function takeLock() {
    if (!wantLock || lock || document.hidden || !navigator.wakeLock) return;
    navigator.wakeLock.request('screen').then(function (l) {
      lock = l;
      l.addEventListener('release', function () { lock = null; });
      if (!wantLock) l.release();
    }, function () {});
  }
  document.addEventListener('visibilitychange', takeLock);
  kit.keepAwake = function (on) {
    wantLock = on;
    if (on) takeLock();
    else if (lock) lock.release();
  };

  kit.askNotify = function () {
    if (typeof Notification !== 'function') return Promise.resolve('unsupported');
    return Promise.resolve(Notification.requestPermission());
  };
  var baseTitle = document.title;
  kit.notify = function (text, popup) {
    if (!document.hidden) return;
    document.title = '\u25cf ' + text;
    if (popup && typeof Notification === 'function' && Notification.permission === 'granted') {
      try {
        var n = new Notification('Harness', { body: text, tag: 'harness' });
        n.onclick = function () { window.focus(); n.close(); };
      } catch (e) { /* some phones only allow this from a service worker */ }
    }
  };
  document.addEventListener('visibilitychange', function () { if (!document.hidden) document.title = baseTitle; });

  // --------------------------------------------------------------- focus
  var FOCUSABLE = 'button:not([disabled]), [href], input:not([type=file]):not([disabled]), textarea, select, summary, [tabindex="0"]';
  var openers = [];
  function top() {
    var all = document.querySelectorAll('.overlay[aria-modal="true"]');
    return all[all.length - 1];
  }
  // Called whenever the number of open dialogs changes.
  kit.dialogs = function (count) {
    while (openers.length > count) {
      var back = openers.pop();
      if (openers.length === count && back && back.isConnected) back.focus({ preventScroll: true });
    }
    if (count > openers.length) {
      openers.push(document.activeElement);
      var box = top();
      if (box) {
        var first = box.querySelector('[data-autofocus]') || box.querySelector('.sheet, .drawer, .palette');
        if (first) {
          if (!first.matches(FOCUSABLE)) first.tabIndex = -1;
          first.focus({ preventScroll: true });
        }
      }
    }
  };
  document.addEventListener('keydown', function (e) {
    var box = e.key === 'Tab' && top();
    if (!box) return;
    var all = [].filter.call(box.querySelectorAll(FOCUSABLE), function (el) {
      return el.offsetParent !== null && !el.classList.contains('overlay-backdrop');
    });
    if (!all.length) return;
    var at = all.indexOf(document.activeElement);
    if (e.shiftKey && at <= 0) { e.preventDefault(); all[all.length - 1].focus(); }
    else if (!e.shiftKey && (at === all.length - 1 || !box.contains(document.activeElement))) { e.preventDefault(); all[0].focus(); }
  });

  kit.isMac = /Mac|iP(hone|ad|od)/.test(navigator.platform || navigator.userAgent || '');
  window.harnessKit = kit;
})();
