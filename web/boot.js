// The CSP allows no inline script, so the loader is its own file.
import init from "/pkg/monitor_client.js";

init().catch(() => {
  const el = document.getElementById("status");
  if (el) el.textContent = "The client failed to load.";
});
