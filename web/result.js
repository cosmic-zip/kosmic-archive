const params = new URLSearchParams(window.location.search);
const list = document.getElementById("results");
const qInput = document.getElementById("q");
const colSelect = document.getElementById("collection");
const scopeSelect = document.getElementById("scope");
const limitSelect = document.getElementById("limit");
const pageInput = document.getElementById("page");
const pager = document.getElementById("pager");
const pageInfo = document.getElementById("page-info");
const prevBtn = document.getElementById("prev-page");
const nextBtn = document.getElementById("next-page");
const tabSearch = document.getElementById("tab-search");
const tabBrowse = document.getElementById("tab-browse");
const searchForm = document.getElementById("search-form");
const crumbs = document.getElementById("crumbs");

let mode = params.get("mode") === "browse" ? "browse" : "search";
let currentPage = Math.max(1, parseInt(params.get("page") || "1", 10) || 1);
let totalPages = 1;
let currentDir = params.get("path") || "";
let activeController = null;

qInput.value = params.get("q") || "";
if (params.get("collection")) colSelect.value = params.get("collection");
if (params.get("scope")) scopeSelect.value = params.get("scope");
if (params.get("limit")) limitSelect.value = params.get("limit");
pageInput.value = String(currentPage);

function syncUrl() {
  const next = new URLSearchParams();
  if (mode === "browse") {
    next.set("mode", "browse");
    if (currentDir) next.set("path", currentDir);
    if (currentPage > 1) next.set("page", String(currentPage));
  } else {
    if (qInput.value.trim()) next.set("q", qInput.value.trim());
    if (colSelect.value !== "all") next.set("collection", colSelect.value);
    if (scopeSelect.value !== "all") next.set("scope", scopeSelect.value);
    if (limitSelect.value !== "50") next.set("limit", limitSelect.value);
    if (currentPage > 1) next.set("page", String(currentPage));
  }
  const qs = next.toString();
  history.replaceState(null, "", qs ? `/result.html?${qs}` : "/result.html");
}

function updatePager(page, pages, total, noun) {
  currentPage = page || 1;
  totalPages = pages || 1;
  if (totalPages <= 1) {
    pager.classList.add("hidden");
    pageInfo.textContent = "";
    return;
  }
  pager.classList.remove("hidden");
  pageInfo.textContent = `Page ${currentPage} of ${totalPages} (${total} ${noun})`;
  prevBtn.disabled = currentPage <= 1;
  nextBtn.disabled = currentPage >= totalPages;
}

function setMode(nextMode) {
  mode = nextMode;
  const isSearch = mode === "search";
  tabSearch.classList.toggle("active", isSearch);
  tabBrowse.classList.toggle("active", !isSearch);
  searchForm.classList.toggle("hidden", !isSearch);
  crumbs.classList.toggle("hidden", isSearch);

  if (isSearch) {
    runSearch(1);
  } else {
    loadDir(currentDir, 1);
  }
}

tabSearch.addEventListener("click", () => setMode("search"));
tabBrowse.addEventListener("click", () => setMode("browse"));

searchForm.addEventListener("submit", (event) => {
  event.preventDefault();
  runSearch(1);
});

prevBtn.addEventListener("click", () => {
  if (currentPage <= 1) return;
  if (mode === "search") runSearch(currentPage - 1);
  else loadDir(currentDir, currentPage - 1);
});

nextBtn.addEventListener("click", () => {
  if (currentPage >= totalPages) return;
  if (mode === "search") runSearch(currentPage + 1);
  else loadDir(currentDir, currentPage + 1);
});

async function runSearch(page = 1) {
  currentPage = Math.max(1, page);
  pageInput.value = String(currentPage);
  syncUrl();

  if (activeController) activeController.abort();
  activeController = new AbortController();

  const qs = new URLSearchParams({
    q: qInput.value.trim(),
    collection: colSelect.value,
    scope: scopeSelect.value,
    limit: limitSelect.value,
    page: String(currentPage),
  });

  try {
    const res = await fetch(`/api/search?${qs.toString()}`, {
      signal: activeController.signal,
    });
    if (!res.ok) {
      pager.classList.add("hidden");
      list.innerHTML = "<li class='meta'>Search error.</li>";
      return;
    }

    const data = await res.json();
    if (data.error) {
      pager.classList.add("hidden");
      list.innerHTML = "<li class='meta'>" + data.error + "</li>";
      return;
    }

    updatePager(data.page, data.total_pages, data.total, "items");

    list.innerHTML = "";
    if (!data.items || data.items.length === 0) {
      list.innerHTML = "<li class='meta'>No results.</li>";
      return;
    }

    for (const item of data.items) {
      const li = document.createElement("li");
      const a = document.createElement("a");
      a.href = item.url;
      a.target = "player-frame";
      a.textContent = item.title || item.rel_path;

      a.addEventListener("click", (event) => {
        const relPath = item.rel_path || "";
        if (!/\.(mp3|ogg|oga|opus|wav|flac|m4a)$/i.test(relPath)) return;
        event.preventDefault();
        playAudioWithEmbeddedCover(item.url, item.title || relPath, relPath);
      });

      const meta = document.createElement("div");
      meta.className = "meta";
      meta.textContent = `${item.kind} · ${item.rel_path}`;

      li.appendChild(a);
      li.appendChild(meta);
      list.appendChild(li);
    }
  } catch (err) {
    if (err.name === "AbortError") return;
    pager.classList.add("hidden");
    list.innerHTML = "<li class='meta'>Search error.</li>";
  }
}

async function loadDir(path, page = 1) {
  currentDir = path || "";
  currentPage = Math.max(1, page);
  syncUrl();

  if (activeController) activeController.abort();
  activeController = new AbortController();

  const limit = parseInt(limitSelect.value || "100", 10) || 100;
  const qs = new URLSearchParams({
    path: currentDir,
    page: String(currentPage),
    limit: String(limit),
  });

  try {
    const res = await fetch(`/api/browse?${qs.toString()}`, {
      signal: activeController.signal,
    });
    const data = await res.json();
    if (data.error) {
      pager.classList.add("hidden");
      list.innerHTML = "<li class='meta'>" + data.error + "</li>";
      return;
    }

    crumbs.innerHTML = "";
    const rootBtn = document.createElement("button");
    rootBtn.type = "button";
    rootBtn.textContent = "/";
    rootBtn.onclick = () => loadDir("", 1);
    crumbs.appendChild(rootBtn);

    if (data.path) {
      const parts = data.path.split("/");
      let acc = "";
      for (const p of parts) {
        acc = acc ? `${acc}/${p}` : p;
        const target = acc;
        const btn = document.createElement("button");
        btn.type = "button";
        btn.textContent = p;
        btn.onclick = () => loadDir(target, 1);
        crumbs.appendChild(btn);
      }
    }

    updatePager(data.page, data.total_pages, data.total, "entries");

    list.innerHTML = "";
    if (data.path && currentPage === 1) {
      const upLi = document.createElement("li");
      const up = document.createElement("span");
      up.className = "dir-link";
      up.textContent = ".. (up)";
      up.onclick = () => loadDir(data.parent, 1);
      upLi.appendChild(up);
      list.appendChild(upLi);
    }

    for (const d of data.dirs || []) {
      const li = document.createElement("li");
      const span = document.createElement("span");
      span.className = "dir-link";
      span.textContent = `[DIR] ${d.name}`;
      span.onclick = () => loadDir(d.path, 1);
      li.appendChild(span);
      list.appendChild(li);
    }

    for (const f of data.files || []) {
      const li = document.createElement("li");
      const a = document.createElement("a");
      a.href = f.url;
      a.target = "player-frame";
      a.textContent = f.name;

      a.addEventListener("click", (event) => {
        const filePath = f.path || "";
        if (!/\.(mp3|ogg|oga|opus|wav|flac|m4a)$/i.test(filePath)) return;
        event.preventDefault();
        playAudioWithEmbeddedCover(f.url, f.name, filePath);
      });

      const meta = document.createElement("div");
      meta.className = "meta";
      meta.textContent = f.path;

      li.appendChild(a);
      li.appendChild(meta);
      list.appendChild(li);
    }
  } catch (err) {
    if (err.name === "AbortError") return;
    pager.classList.add("hidden");
    list.innerHTML = "<li class='meta'>Directory error.</li>";
  }
}

if (mode === "browse") {
  tabSearch.classList.remove("active");
  tabBrowse.classList.add("active");
  searchForm.classList.add("hidden");
  crumbs.classList.remove("hidden");
  loadDir(currentDir, currentPage);
} else {
  runSearch(currentPage);
}

function readUint32BE(view, offset) {
  return view.getUint32(offset, false);
}

function readSynchsafe(bytes, offset) {
  return (
    ((bytes[offset] & 0x7f) << 21) |
    ((bytes[offset + 1] & 0x7f) << 14) |
    ((bytes[offset + 2] & 0x7f) << 7) |
    (bytes[offset + 3] & 0x7f)
  );
}

function parseId3Picture(buffer) {
  const bytes = new Uint8Array(buffer);
  if (
    bytes.length < 10 ||
    bytes[0] !== 0x49 ||
    bytes[1] !== 0x44 ||
    bytes[2] !== 0x33
  ) {
    return null;
  }

  const version = bytes[3];
  const tagSize = readSynchsafe(bytes, 6);
  const limit = Math.min(bytes.length, 10 + tagSize);
  let pos = 10;

  while (pos + 10 <= limit) {
    const id = String.fromCharCode(
      bytes[pos],
      bytes[pos + 1],
      bytes[pos + 2],
      bytes[pos + 3],
    );
    const size =
      version === 4
        ? readSynchsafe(bytes, pos + 4)
        : readUint32BE(new DataView(buffer), pos + 4);
    if (size <= 0 || pos + 10 + size > limit) break;

    if (id === "APIC") {
      let p = pos + 10;
      const mimeEnd = bytes.indexOf(0x00, p);
      if (mimeEnd === -1) return null;
      const mime =
        new TextDecoder().decode(bytes.slice(p, mimeEnd)) || "image/jpeg";
      p = mimeEnd + 2; // skip null terminator + picture type byte

      if (version === 4 || version === 3) {
        // skip description (terminated by 0x00 or 0x00 0x00)
        while (p < pos + 10 + size) {
          if (bytes[p] === 0x00) {
            p += 1;
            break;
          }
          p += 1;
        }
      }
      const imgBytes = bytes.slice(p, pos + 10 + size);
      return new Blob([imgBytes], { type: mime });
    }
    pos += 10 + size;
  }
  return null;
}

function parseFlacPicture(buffer) {
  const view = new DataView(buffer);
  const bytes = new Uint8Array(buffer);
  // "fLaC"
  if (bytes.length < 8 || view.getUint32(0, false) !== 0x664c6143) return null;

  let pos = 4;
  while (pos + 4 <= bytes.length) {
    const header = view.getUint32(pos, false);
    const isLast = header >>> 31 === 1;
    const blockType = (header >>> 24) & 0x7f;
    const length = header & 0x00ffffff;
    pos += 4;

    if (pos + length > bytes.length) break;

    if (blockType === 6) {
      // PICTURE block
      const dv = new DataView(buffer, pos, length);
      let p = 4; // skip picture type
      const mimeLen = dv.getUint32(p, false);
      p += 4;
      const mime =
        new TextDecoder().decode(bytes.slice(pos + p, pos + p + mimeLen)) ||
        "image/jpeg";
      p += mimeLen;
      const descLen = dv.getUint32(p, false);
      p += 4 + descLen;
      p += 16; // width, height, depth, colors
      const dataLen = dv.getUint32(p, false);
      p += 4;
      const imgBytes = bytes.slice(pos + p, pos + p + dataLen);
      return new Blob([imgBytes], { type: mime });
    }

    pos += length;
    if (isLast) break;
  }
  return null;
}

async function extractCoverUrl(audioUrl, relPath) {
  const res = await fetch(audioUrl, { headers: { Range: "bytes=0-262143" } });
  if (!res.ok && res.status !== 206) return null;

  const buf = await res.arrayBuffer();
  const blob = /\.flac$/i.test(relPath)
    ? parseFlacPicture(buf)
    : parseId3Picture(buf);
  return blob ? URL.createObjectURL(blob) : null;
}

async function playAudioWithEmbeddedCover(url, title, relPath) {
  const fallbackGif = "/images/equalizer.gif";
  const coverUrl = await extractCoverUrl(url, relPath);
  const imgSrc = coverUrl || fallbackGif;

  player.srcdoc = `<!doctype html>
    <body style="margin:0;min-height:100vh;background:#09090b;color:#f4f4f5;font-family:sans-serif;display:grid;grid-template-rows:minmax(0,1fr) auto;gap:8px;align-content:center;justify-items:center;padding:8px;box-sizing:border-box">
      <img src="${imgSrc}" onerror="this.onerror=null;this.src='${fallbackGif}'"
           style="width:100%;max-width:360px;height:100%;max-height:240px;min-height:0;object-fit:cover;border-radius:4px;background:#18181d">
      <div style="width:100%;max-width:420px;min-width:0;text-align:center">
        <div style="font-size:12px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis">${title}</div>
        <audio src="${url}" controls autoplay style="width:100%;height:32px;margin-top:4px"></audio>
      </div>
    </body>`;
}
