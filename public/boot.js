// Shows startup errors instead of a blank window.
(function () {
  function show(msg) {
    var el = document.getElementById("boot-error");
    if (!el) {
      el = document.createElement("pre");
      el.id = "boot-error";
      el.style.cssText = "position:fixed;left:12px;bottom:12px;right:12px;z-index:999;margin:0;padding:10px;background:#3b0d0d;color:#fecaca;font:12px Consolas,monospace;white-space:pre-wrap;border-radius:6px;max-height:40vh;overflow:auto";
      document.body.appendChild(el);
    }
    el.textContent += msg + "\n";
  }
  window.addEventListener("error", function (e) {
    show("오류: " + (e.message || e.error) + (e.filename ? " (" + e.filename.split("/").pop() + ":" + e.lineno + ")" : ""));
  });
  window.addEventListener("unhandledrejection", function (e) {
    var r = e.reason;
    show("오류: " + (r && (r.stack || r.message) ? r.stack || r.message : JSON.stringify(r)));
  });
})();
