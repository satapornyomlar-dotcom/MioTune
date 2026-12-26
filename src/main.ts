import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { check as checkDesktopUpdate, type Update } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";

type BitrateQuality = "low" | "normal";
type ActiveTab = "home" | "results" | "upnext" | "playlists";

interface Track {
  id: string;
  title: string;
  artist: string;
  thumbnail: string;
  durationSecs: number;
}

interface AudioStreamInfo {
  url: string;
  mimeType: string;
  codec: string;
  bitrate: number;
  qualityLabel: string;
}

interface StreamSelection {
  track: Track;
  stream: AudioStreamInfo;
  related: Track[];
  instanceUsed: string;
}

interface PlaybackPayload {
  selection: StreamSelection;
  playbackUrl: string;
  cached: boolean;
  cacheBytes: number;
  totalCacheBytes: number;
}

interface HomeFeed {
  recent: Track[];
  top: Track[];
  recommended: Track[];
}

interface SavedPlaylist {
  id: string;
  name: string;
  tracks: Track[];
}

interface CacheStats {
  fileCount: number;
  totalBytes: number;
  maxBytes: number;
}

interface ReleaseUpdateInfo {
  currentVersion: string;
  latestVersion: string;
  hasUpdate: boolean;
  releaseUrl: string;
  apkUrl: string | null;
  exeUrl: string | null;
  notes: string;
}

const isTauriEnv = (): boolean =>
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

const brandBtn = document.getElementById("brand-btn") as HTMLButtonElement;
const contentEl = document.querySelector(".content") as HTMLElement;
const searchForm = document.getElementById("search-form") as HTMLFormElement;
const searchInput = document.getElementById("search-input") as HTMLInputElement;
const updateBanner = document.getElementById("update-banner") as HTMLDivElement;
const updateBannerText = document.getElementById("update-banner-text") as HTMLSpanElement;
const updateActionBtn = document.getElementById("update-action-btn") as HTMLButtonElement;
const updateDismissBtn = document.getElementById("update-dismiss-btn") as HTMLButtonElement;
const statusBanner = document.getElementById("status-banner") as HTMLDivElement;
const listHeading = document.getElementById("list-heading") as HTMLHeadingElement;
const mainViewEl = document.getElementById("main-view") as HTMLDivElement;

const tabHomeBtn = document.getElementById("tab-home") as HTMLButtonElement;
const tabResultsBtn = document.getElementById("tab-results") as HTMLButtonElement;
const tabUpNextBtn = document.getElementById("tab-upnext") as HTMLButtonElement;
const tabPlaylistsBtn = document.getElementById("tab-playlists") as HTMLButtonElement;

const playlistImportBar = document.getElementById("playlist-import-bar") as HTMLDivElement;
const playlistUrlInput = document.getElementById("playlist-url-input") as HTMLInputElement;
const playlistImportBtn = document.getElementById("playlist-import-btn") as HTMLButtonElement;

const bitrateLowBtn = document.getElementById("bitrate-low") as HTMLButtonElement;
const bitrateNormalBtn = document.getElementById("bitrate-normal") as HTMLButtonElement;

const audioEl = document.getElementById("audio-el") as HTMLAudioElement;
const seekBar = document.getElementById("seek-bar") as HTMLInputElement;
const volumeBar = document.getElementById("volume-bar") as HTMLInputElement;
const playBtn = document.getElementById("play-btn") as HTMLButtonElement;
const playIcon = document.getElementById("play-icon") as unknown as SVGSVGElement;
const prevBtn = document.getElementById("prev-btn") as HTMLButtonElement;
const nextBtn = document.getElementById("next-btn") as HTMLButtonElement;
const timeDisplay = document.getElementById("time-display") as HTMLSpanElement;

const npThumb = document.getElementById("np-thumb") as HTMLImageElement;
const npTitle = document.getElementById("np-title") as HTMLDivElement;
const npArtist = document.getElementById("np-artist") as HTMLDivElement;
const streamBadge = document.getElementById("stream-badge") as HTMLSpanElement;

const settingsBtn = document.getElementById("settings-btn") as HTMLButtonElement;
const settingsModal = document.getElementById("settings-modal") as HTMLDivElement;
const updateStatusText = document.getElementById("update-status-text") as HTMLDivElement;
const checkUpdateBtn = document.getElementById("check-update-btn") as HTMLButtonElement;
const cacheStatsText = document.getElementById("cache-stats-text") as HTMLDivElement;
const clearCacheBtn = document.getElementById("clear-cache-btn") as HTMLButtonElement;
const instancesTextarea = document.getElementById("instances-textarea") as HTMLTextAreaElement;
const modalClose = document.getElementById("modal-close") as HTMLButtonElement;
const modalCancel = document.getElementById("modal-cancel") as HTMLButtonElement;
const modalSave = document.getElementById("modal-save") as HTMLButtonElement;

let quality: BitrateQuality = "normal";
let activeTab: ActiveTab = "home";
let homeFeed: HomeFeed = { recent: [], top: [], recommended: [] };
let searchResults: Track[] = [];
let upNextQueue: Track[] = [];
let playlists: SavedPlaylist[] = [];
let playedHistory: Track[] = [];
let currentTrack: Track | null = null;
let isSeeking = false;
let playRequestSeq = 0;
let pendingDesktopUpdate: Update | null = null;
let pendingReleaseUpdate: ReleaseUpdateInfo | null = null;

audioEl.volume = Number(volumeBar.value);

function formatTime(totalSecs: number): string {
  if (!Number.isFinite(totalSecs) || totalSecs < 0) return "0:00";
  const secs = Math.floor(totalSecs);
  const mins = Math.floor(secs / 60);
  const rem = secs % 60;
  return `${mins}:${rem < 10 ? "0" : ""}${rem}`;
}

function formatMb(bytes: number): string {
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function showStatus(message: string, isError = false): void {
  statusBanner.textContent = message;
  statusBanner.classList.remove("hidden", "error");
  if (isError) {
    statusBanner.classList.add("error");
  }
}

function hideStatus(): void {
  statusBanner.classList.add("hidden");
}

async function runUpdateCheck(manual = false): Promise<void> {
  if (!isTauriEnv()) {
    if (manual) updateStatusText.textContent = "Available inside installed app only";
    return;
  }

  if (manual) {
    updateStatusText.textContent = "Checking for updates...";
  }

  // 1) Try native Desktop signed auto-updater first (Windows/macOS/Linux)
  try {
    const update = await checkDesktopUpdate();
    if (update) {
      pendingDesktopUpdate = update;
      pendingReleaseUpdate = null;
      updateBannerText.textContent = `MioTune v${update.version} is available!`;
      updateActionBtn.textContent = "Update & Restart";
      updateBanner.classList.remove("hidden");
      updateStatusText.textContent = `Update v${update.version} ready to install`;
      return;
    }
  } catch {
    // Falls back to cross-platform GitHub Releases checker (Android / unsigned builds)
  }

  // 2) Cross-platform GitHub Release check (works on Android APK & Desktop)
  try {
    const info = await invoke<ReleaseUpdateInfo>("check_release_update");
    if (info.hasUpdate) {
      pendingReleaseUpdate = info;
      pendingDesktopUpdate = null;
      const isAndroid = /android/i.test(navigator.userAgent);
      updateBannerText.textContent = `MioTune v${info.latestVersion} is available!`;
      updateActionBtn.textContent = isAndroid && info.apkUrl ? "Download APK" : "Download Update";
      updateBanner.classList.remove("hidden");
      updateStatusText.textContent = `New version v${info.latestVersion} available`;
    } else if (manual) {
      updateStatusText.textContent = `You're up to date (v${info.currentVersion})`;
    }
  } catch (err) {
    if (manual) {
      updateStatusText.textContent = `Check failed: ${String(err)}`;
    }
  }
}

updateDismissBtn.addEventListener("click", () => {
  updateBanner.classList.add("hidden");
});

updateActionBtn.addEventListener("click", async () => {
  if (pendingDesktopUpdate) {
    updateActionBtn.disabled = true;
    updateActionBtn.textContent = "Updating...";
    try {
      await pendingDesktopUpdate.downloadAndInstall();
      await relaunch();
    } catch (err) {
      updateActionBtn.disabled = false;
      updateActionBtn.textContent = "Retry Update";
      showStatus(`Auto-update failed: ${String(err)}`, true);
    }
    return;
  }

  if (pendingReleaseUpdate) {
    const isAndroid = /android/i.test(navigator.userAgent);
    const targetUrl =
      (isAndroid ? pendingReleaseUpdate.apkUrl : pendingReleaseUpdate.exeUrl) ||
      pendingReleaseUpdate.releaseUrl;
    if (targetUrl) {
      window.open(targetUrl, "_blank");
    }
  }
});

checkUpdateBtn.addEventListener("click", () => {
  void runUpdateCheck(true);
});

function setPlayIcon(isPlaying: boolean): void {
  playIcon.innerHTML = isPlaying
    ? '<path d="M6 19h4V5H6v14zm8-14v14h4V5h-4z" />'
    : '<path d="M8 5v14l11-7z" />';
}

function createTrackRow(track: Track): HTMLButtonElement {
  const row = document.createElement("button");
  row.type = "button";
  row.className = "track-row";
  if (currentTrack && currentTrack.id === track.id) {
    row.classList.add("playing");
  }

  const img = document.createElement("img");
  img.className = "track-thumb";
  img.src = track.thumbnail || "";
  img.alt = "";
  img.loading = "lazy";

  const info = document.createElement("div");
  info.className = "track-info";

  const title = document.createElement("div");
  title.className = "track-title";
  title.textContent = track.title;

  const artist = document.createElement("div");
  artist.className = "track-artist";
  artist.textContent = track.artist;

  info.appendChild(title);
  info.appendChild(artist);

  const dur = document.createElement("span");
  dur.className = "track-duration";
  dur.textContent = formatTime(track.durationSecs);

  row.appendChild(img);
  row.appendChild(info);
  row.appendChild(dur);

  row.addEventListener("click", () => {
    void playTrack(track);
  });

  return row;
}

function renderEmpty(icon: string, title: string, sub: string): void {
  const empty = document.createElement("div");
  empty.className = "empty-state";
  empty.innerHTML = `<div class="empty-icon">${icon}</div><p class="empty-title">${title}</p><p class="empty-sub">${sub}</p>`;
  mainViewEl.appendChild(empty);
}

function renderView(): void {
  tabHomeBtn.classList.toggle("active", activeTab === "home");
  tabResultsBtn.classList.toggle("active", activeTab === "results");
  tabUpNextBtn.classList.toggle("active", activeTab === "upnext");
  tabPlaylistsBtn.classList.toggle("active", activeTab === "playlists");
  playlistImportBar.classList.toggle("hidden", activeTab !== "playlists");

  mainViewEl.innerHTML = "";

  if (activeTab === "home") {
    listHeading.textContent = "Home";
    const hasAny =
      homeFeed.recommended.length > 0 ||
      homeFeed.top.length > 0 ||
      homeFeed.recent.length > 0;

    if (!hasAny) {
      renderEmpty(
        "♪",
        "Audio-only. Zero clutter.",
        "Search and play a few songs to unlock local recommendations tailored to your listening."
      );
      return;
    }

    if (homeFeed.recommended.length > 0) {
      const h = document.createElement("div");
      h.className = "sub-heading";
      h.textContent = "Recommended For You";
      mainViewEl.appendChild(h);
      for (const t of homeFeed.recommended) {
        mainViewEl.appendChild(createTrackRow(t));
      }
    }

    if (homeFeed.top.length > 0) {
      const h = document.createElement("div");
      h.className = "sub-heading";
      h.textContent = "Listen Again";
      mainViewEl.appendChild(h);
      for (const t of homeFeed.top) {
        mainViewEl.appendChild(createTrackRow(t));
      }
    }
    return;
  }

  if (activeTab === "results") {
    listHeading.textContent =
      searchResults.length > 0 ? `Results (${searchResults.length})` : "Search Music";
    if (searchResults.length === 0) {
      renderEmpty("⌕", "No search results yet", "Type a song or artist in the search bar above.");
      return;
    }
    for (const t of searchResults) {
      mainViewEl.appendChild(createTrackRow(t));
    }
    return;
  }

  if (activeTab === "upnext") {
    listHeading.textContent = `Up Next (${upNextQueue.length})`;
    if (upNextQueue.length === 0) {
      renderEmpty("≡", "Up Next is empty", "Play any song to populate related tracks automatically.");
      return;
    }
    for (const t of upNextQueue) {
      mainViewEl.appendChild(createTrackRow(t));
    }
    return;
  }

  if (activeTab === "playlists") {
    listHeading.textContent = `Playlists (${playlists.length})`;
    if (playlists.length === 0) {
      renderEmpty(
        "♫",
        "No playlists saved",
        "Paste an Unlisted or Public YouTube / YouTube Music playlist URL above to import it."
      );
      return;
    }

    for (const pl of playlists) {
      const card = document.createElement("div");
      card.className = "playlist-card";

      const meta = document.createElement("div");
      meta.className = "playlist-card-meta";
      const title = document.createElement("div");
      title.className = "playlist-card-title";
      title.textContent = pl.name;
      const sub = document.createElement("div");
      sub.className = "playlist-card-sub";
      sub.textContent = `${pl.tracks.length} tracks`;
      meta.appendChild(title);
      meta.appendChild(sub);

      const actions = document.createElement("div");
      actions.className = "playlist-card-actions";

      const playAll = document.createElement("button");
      playAll.type = "button";
      playAll.className = "pill-btn active";
      playAll.textContent = "Play";
      playAll.addEventListener("click", () => {
        if (pl.tracks.length === 0) return;
        upNextQueue = pl.tracks.slice(1);
        activeTab = "upnext";
        void playTrack(pl.tracks[0]);
      });

      const delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.className = "pill-btn";
      delBtn.textContent = "Delete";
      delBtn.addEventListener("click", async () => {
        if (!isTauriEnv()) return;
        try {
          playlists = await invoke<SavedPlaylist[]>("delete_playlist", {
            playlistId: pl.id,
          });
          renderView();
        } catch (err) {
          showStatus(`Delete failed: ${String(err)}`, true);
        }
      });

      actions.appendChild(playAll);
      actions.appendChild(delBtn);

      card.appendChild(meta);
      card.appendChild(actions);
      mainViewEl.appendChild(card);
    }
  }
}

async function refreshHomeFeed(): Promise<void> {
  if (!isTauriEnv()) return;
  try {
    homeFeed = await invoke<HomeFeed>("get_home_feed");
    if (activeTab === "home") {
      renderView();
    }
  } catch {
    // Non-fatal on startup
  }
}

async function refreshPlaylists(): Promise<void> {
  if (!isTauriEnv()) return;
  try {
    playlists = await invoke<SavedPlaylist[]>("list_playlists");
    if (activeTab === "playlists") {
      renderView();
    }
  } catch {
    // Non-fatal
  }
}

async function handleSearch(query: string): Promise<void> {
  const trimmed = query.trim();
  if (!trimmed) return;

  if (!isTauriEnv()) {
    showStatus("UI Preview Mode: Run the Tauri desktop build to search live via Rust.");
    return;
  }

  showStatus(`Searching "${trimmed}"...`);
  try {
    const results = await invoke<Track[]>("search_songs", { query: trimmed });
    searchResults = results;
    activeTab = "results";
    renderView();
    if (results.length === 0) {
      showStatus("No songs found. Try another query.");
    } else {
      hideStatus();
    }
  } catch (err) {
    showStatus(`Search failed: ${String(err)}`, true);
  }
}

async function playTrack(track: Track): Promise<void> {
  if (!isTauriEnv()) {
    showStatus("UI Preview Mode: Audio streaming runs inside the Tauri app.");
    return;
  }

  if (currentTrack && currentTrack.id !== track.id) {
    playedHistory.push(currentTrack);
    if (playedHistory.length > 30) {
      playedHistory.shift();
    }
  }

  const reqSeq = ++playRequestSeq;

  currentTrack = track;
  npTitle.textContent = track.title;
  npArtist.textContent = `Loading (${quality === "low" ? "Low" : "128k"})...`;
  if (track.thumbnail) {
    npThumb.src = track.thumbnail;
    npThumb.classList.remove("hidden");
  }
  renderView();

  try {
    const payload = await invoke<PlaybackPayload>("get_audio_stream", {
      videoId: track.id,
      quality,
    });

    if (reqSeq !== playRequestSeq) {
      return;
    }

    const { selection, playbackUrl, cached } = payload;
    currentTrack = selection.track;
    npTitle.textContent = selection.track.title;
    npArtist.textContent = selection.track.artist;
    if (selection.track.thumbnail) {
      npThumb.src = selection.track.thumbnail;
      npThumb.classList.remove("hidden");
    }

    const codecLabel = selection.stream.codec
      ? selection.stream.codec.toUpperCase()
      : "AUDIO";
    streamBadge.textContent = cached
      ? `CACHED · ${codecLabel} ${selection.stream.qualityLabel}`
      : `${codecLabel} · ${selection.stream.qualityLabel}`;
    streamBadge.title = `Source: ${selection.instanceUsed}`;
    streamBadge.classList.remove("hidden");
    streamBadge.classList.toggle("cached", cached);

    audioEl.src = playbackUrl;
    await audioEl.play();
    setPlayIcon(true);
    hideStatus();
    renderView();

    // Populate Up Next & pre-cache next track asynchronously so playback starts instantly
    void populateUpNextAndPrefetch(selection.track.id, selection.related);
  } catch (err) {
    if (reqSeq !== playRequestSeq) return;
    npArtist.textContent = "Playback failed";
    setPlayIcon(false);
    showStatus(`Stream error: ${String(err)}`, true);
  }
}

async function populateUpNextAndPrefetch(
  videoId: string,
  initialRelated: Track[]
): Promise<void> {
  let related = initialRelated;
  if (related.length === 0 && upNextQueue.length < 3) {
    try {
      related = await invoke<Track[]>("get_related_tracks", { videoId });
    } catch {
      related = [];
    }
  }

  if (related.length > 0 && upNextQueue.length < 3) {
    const seen = new Set(playedHistory.map((t) => t.id));
    seen.add(videoId);
    for (const existing of upNextQueue) {
      seen.add(existing.id);
    }
    const additions = related.filter((t) => !seen.has(t.id));
    upNextQueue = upNextQueue.concat(additions);
    if (activeTab === "upnext") {
      renderView();
    }
  }

  const nextTrack = upNextQueue[0];
  if (nextTrack) {
    try {
      await invoke<boolean>("prefetch_track", {
        videoId: nextTrack.id,
        quality,
      });
    } catch {
      // Background prefetch failure is non-fatal
    }
  }
}

function togglePlay(): void {
  if (!audioEl.src) return;
  if (audioEl.paused) {
    void audioEl.play();
  } else {
    audioEl.pause();
  }
}

function playNext(): void {
  const next = upNextQueue.shift();
  if (next) {
    void playTrack(next);
    return;
  }
  if (searchResults.length > 0 && currentTrack) {
    const idx = searchResults.findIndex((t) => t.id === currentTrack?.id);
    if (idx >= 0 && idx + 1 < searchResults.length) {
      void playTrack(searchResults[idx + 1]);
    }
  }
}

function playPrev(): void {
  if (audioEl.currentTime > 3) {
    audioEl.currentTime = 0;
    return;
  }
  const prev = playedHistory.pop();
  if (prev) {
    void playTrack(prev);
  }
}

function adjustVolume(delta: number): void {
  const next = Math.min(1, Math.max(0, audioEl.volume + delta));
  audioEl.volume = next;
  volumeBar.value = String(next);
}

function setBitrate(nextQuality: BitrateQuality): void {
  quality = nextQuality;
  bitrateLowBtn.classList.toggle("active", quality === "low");
  bitrateNormalBtn.classList.toggle("active", quality === "normal");
}

function goHome(): void {
  activeTab = "home";
  renderView();
  contentEl.scrollTop = 0;
  void refreshHomeFeed();
}

brandBtn.addEventListener("click", goHome);

searchForm.addEventListener("submit", (e) => {
  e.preventDefault();
  void handleSearch(searchInput.value);
});

tabHomeBtn.addEventListener("click", goHome);

tabResultsBtn.addEventListener("click", () => {
  activeTab = "results";
  renderView();
});

tabUpNextBtn.addEventListener("click", () => {
  activeTab = "upnext";
  renderView();
});

tabPlaylistsBtn.addEventListener("click", () => {
  activeTab = "playlists";
  renderView();
  void refreshPlaylists();
});

playlistImportBtn.addEventListener("click", async () => {
  const raw = playlistUrlInput.value.trim();
  if (!raw) return;
  if (!isTauriEnv()) {
    showStatus("UI Preview Mode: Playlist import runs inside the Tauri app.");
    return;
  }
  showStatus("Importing playlist...");
  try {
    const saved = await invoke<SavedPlaylist>("import_playlist", { urlOrId: raw });
    playlistUrlInput.value = "";
    await refreshPlaylists();
    showStatus(`Imported "${saved.name}" (${saved.tracks.length} tracks).`);
  } catch (err) {
    showStatus(`Playlist import failed: ${String(err)}`, true);
  }
});

bitrateLowBtn.addEventListener("click", () => setBitrate("low"));
bitrateNormalBtn.addEventListener("click", () => setBitrate("normal"));

playBtn.addEventListener("click", togglePlay);
prevBtn.addEventListener("click", playPrev);
nextBtn.addEventListener("click", playNext);

audioEl.addEventListener("play", () => setPlayIcon(true));
audioEl.addEventListener("pause", () => setPlayIcon(false));
audioEl.addEventListener("ended", playNext);

audioEl.addEventListener("timeupdate", () => {
  if (isSeeking) return;
  const duration = audioEl.duration || currentTrack?.durationSecs || 0;
  if (duration > 0) {
    seekBar.max = String(duration);
    seekBar.value = String(audioEl.currentTime);
  }
  timeDisplay.textContent = `${formatTime(audioEl.currentTime)} / ${formatTime(duration)}`;
});

seekBar.addEventListener("input", () => {
  isSeeking = true;
});

seekBar.addEventListener("change", () => {
  audioEl.currentTime = Number(seekBar.value);
  isSeeking = false;
});

volumeBar.addEventListener("input", () => {
  audioEl.volume = Number(volumeBar.value);
});

async function openSettingsModal(): Promise<void> {
  if (!isTauriEnv()) {
    cacheStatsText.textContent = "0.0 MB / 200.0 MB (0 tracks)";
    instancesTextarea.value =
      "https://pipedapi.kavin.rocks\nhttps://api.piped.private.coffee\nhttps://pipedapi.adminforge.de";
    settingsModal.classList.remove("hidden");
    return;
  }

  try {
    const [list, stats] = await Promise.all([
      invoke<string[]>("get_instances"),
      invoke<CacheStats>("get_cache_stats"),
    ]);
    instancesTextarea.value = list.join("\n");
    cacheStatsText.textContent = `${formatMb(stats.totalBytes)} / ${formatMb(stats.maxBytes)} (${stats.fileCount} tracks)`;
    settingsModal.classList.remove("hidden");
  } catch (err) {
    showStatus(`Failed to load settings: ${String(err)}`, true);
  }
}

function closeSettingsModal(): void {
  settingsModal.classList.add("hidden");
}

settingsBtn.addEventListener("click", () => {
  void openSettingsModal();
});
modalClose.addEventListener("click", closeSettingsModal);
modalCancel.addEventListener("click", closeSettingsModal);

clearCacheBtn.addEventListener("click", async () => {
  if (!isTauriEnv()) return;
  try {
    const stats = await invoke<CacheStats>("clear_cache");
    cacheStatsText.textContent = `${formatMb(stats.totalBytes)} / ${formatMb(stats.maxBytes)} (${stats.fileCount} tracks)`;
    showStatus("Rolling cache cleared.");
  } catch (err) {
    showStatus(`Failed to clear cache: ${String(err)}`, true);
  }
});

modalSave.addEventListener("click", async () => {
  const lines = instancesTextarea.value
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0);

  if (!isTauriEnv()) {
    closeSettingsModal();
    return;
  }

  try {
    await invoke<string[]>("set_instances", { instances: lines });
    closeSettingsModal();
    showStatus(`Saved ${lines.length} Piped fallback instance(s).`);
  } catch (err) {
    showStatus(`Invalid instances: ${String(err)}`, true);
  }
});

if (isTauriEnv()) {
  void listen<string>("miotune-hotkey", (event) => {
    switch (event.payload) {
      case "toggle-play":
        togglePlay();
        break;
      case "next":
        playNext();
        break;
      case "prev":
        playPrev();
        break;
      case "vol-up":
        adjustVolume(0.08);
        break;
      case "vol-down":
        adjustVolume(-0.08);
        break;
    }
  });
  void refreshHomeFeed();
  void refreshPlaylists();
  void runUpdateCheck(false);
} else {
  showStatus("UI Preview Mode (Browser): Run the GitHub Actions Windows build to stream audio.");
}

renderView();
