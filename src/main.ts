import { invoke } from "@tauri-apps/api/core";

type BitrateQuality = "low" | "normal";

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

const isTauriEnv = (): boolean =>
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

const searchForm = document.getElementById("search-form") as HTMLFormElement;
const searchInput = document.getElementById("search-input") as HTMLInputElement;
const statusBanner = document.getElementById("status-banner") as HTMLDivElement;
const listHeading = document.getElementById("list-heading") as HTMLHeadingElement;
const trackListEl = document.getElementById("track-list") as HTMLDivElement;
const tabResultsBtn = document.getElementById("tab-results") as HTMLButtonElement;
const tabUpNextBtn = document.getElementById("tab-upnext") as HTMLButtonElement;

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

const instancesBtn = document.getElementById("instances-btn") as HTMLButtonElement;
const instancesModal = document.getElementById("instances-modal") as HTMLDivElement;
const instancesTextarea = document.getElementById("instances-textarea") as HTMLTextAreaElement;
const modalClose = document.getElementById("modal-close") as HTMLButtonElement;
const modalCancel = document.getElementById("modal-cancel") as HTMLButtonElement;
const modalSave = document.getElementById("modal-save") as HTMLButtonElement;

let quality: BitrateQuality = "normal";
let activeTab: "results" | "upnext" = "results";
let searchResults: Track[] = [];
let upNextQueue: Track[] = [];
let playedHistory: Track[] = [];
let currentTrack: Track | null = null;
let isSeeking = false;

audioEl.volume = Number(volumeBar.value);

function formatTime(totalSecs: number): string {
  if (!Number.isFinite(totalSecs) || totalSecs < 0) return "0:00";
  const secs = Math.floor(totalSecs);
  const mins = Math.floor(secs / 60);
  const rem = secs % 60;
  return `${mins}:${rem < 10 ? "0" : ""}${rem}`;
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

function setPlayIcon(isPlaying: boolean): void {
  playIcon.innerHTML = isPlaying
    ? '<path d="M6 19h4V5H6v14zm8-14v14h4V5h-4z" />'
    : '<path d="M8 5v14l11-7z" />';
}

function renderTrackList(): void {
  const tracks = activeTab === "results" ? searchResults : upNextQueue;
  listHeading.textContent =
    activeTab === "results"
      ? searchResults.length > 0
        ? `Results (${searchResults.length})`
        : "Search Music"
      : `Up Next (${upNextQueue.length})`;

  tabResultsBtn.classList.toggle("active", activeTab === "results");
  tabUpNextBtn.classList.toggle("active", activeTab === "upnext");

  trackListEl.innerHTML = "";

  if (tracks.length === 0) {
    const empty = document.createElement("div");
    empty.className = "empty-state";
    empty.innerHTML =
      activeTab === "results"
        ? '<div class="empty-icon">♪</div><p class="empty-title">Audio-only. Zero clutter.</p><p class="empty-sub">Type a song or artist above to stream directly without video or ads.</p>'
        : '<div class="empty-icon">≡</div><p class="empty-title">Up Next is empty</p><p class="empty-sub">Play any song to populate related tracks automatically.</p>';
    trackListEl.appendChild(empty);
    return;
  }

  for (const track of tracks) {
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

    trackListEl.appendChild(row);
  }
}

async function handleSearch(query: string): Promise<void> {
  const trimmed = query.trim();
  if (!trimmed) return;

  if (!isTauriEnv()) {
    showStatus("UI Preview Mode: Install/run the Tauri desktop build to search live via Rust.", false);
    return;
  }

  showStatus(`Searching "${trimmed}"...`);
  try {
    const results = await invoke<Track[]>("search_songs", { query: trimmed });
    searchResults = results;
    activeTab = "results";
    renderTrackList();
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
    showStatus("UI Preview Mode: Audio streaming runs inside the Tauri app.", false);
    return;
  }

  if (currentTrack && currentTrack.id !== track.id) {
    playedHistory.push(currentTrack);
    if (playedHistory.length > 30) {
      playedHistory.shift();
    }
  }

  currentTrack = track;
  npTitle.textContent = track.title;
  npArtist.textContent = `Loading (${quality === "low" ? "Low" : "128k"})...`;
  if (track.thumbnail) {
    npThumb.src = track.thumbnail;
    npThumb.classList.remove("hidden");
  }
  renderTrackList();

  try {
    const selection = await invoke<StreamSelection>("get_audio_stream", {
      videoId: track.id,
      quality,
    });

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
    streamBadge.textContent = `${codecLabel} · ${selection.stream.qualityLabel}`;
    streamBadge.title = `Instance: ${selection.instanceUsed}`;
    streamBadge.classList.remove("hidden");

    if (selection.related.length > 0) {
      const seen = new Set(playedHistory.map((t) => t.id));
      seen.add(selection.track.id);
      upNextQueue = selection.related.filter((t) => !seen.has(t.id));
    }

    audioEl.src = selection.stream.url;
    await audioEl.play();
    setPlayIcon(true);
    hideStatus();
    renderTrackList();
  } catch (err) {
    npArtist.textContent = "Playback failed";
    setPlayIcon(false);
    showStatus(`Stream error: ${String(err)}`, true);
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

function setBitrate(nextQuality: BitrateQuality): void {
  quality = nextQuality;
  bitrateLowBtn.classList.toggle("active", quality === "low");
  bitrateNormalBtn.classList.toggle("active", quality === "normal");
}

searchForm.addEventListener("submit", (e) => {
  e.preventDefault();
  void handleSearch(searchInput.value);
});

tabResultsBtn.addEventListener("click", () => {
  activeTab = "results";
  renderTrackList();
});

tabUpNextBtn.addEventListener("click", () => {
  activeTab = "upnext";
  renderTrackList();
});

bitrateLowBtn.addEventListener("click", () => setBitrate("low"));
bitrateNormalBtn.addEventListener("click", () => setBitrate("normal"));

playBtn.addEventListener("click", () => {
  if (!audioEl.src) return;
  if (audioEl.paused) {
    void audioEl.play();
  } else {
    audioEl.pause();
  }
});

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

async function openInstancesModal(): Promise<void> {
  if (!isTauriEnv()) {
    instancesTextarea.value =
      "https://pipedapi.kavin.rocks\nhttps://api.piped.private.coffee\nhttps://pipedapi.adminforge.de";
    instancesModal.classList.remove("hidden");
    return;
  }

  try {
    const list = await invoke<string[]>("get_instances");
    instancesTextarea.value = list.join("\n");
    instancesModal.classList.remove("hidden");
  } catch (err) {
    showStatus(`Failed to load instances: ${String(err)}`, true);
  }
}

function closeInstancesModal(): void {
  instancesModal.classList.add("hidden");
}

instancesBtn.addEventListener("click", () => {
  void openInstancesModal();
});
modalClose.addEventListener("click", closeInstancesModal);
modalCancel.addEventListener("click", closeInstancesModal);

modalSave.addEventListener("click", async () => {
  const lines = instancesTextarea.value
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0);

  if (!isTauriEnv()) {
    closeInstancesModal();
    return;
  }

  try {
    await invoke<string[]>("set_instances", { instances: lines });
    closeInstancesModal();
    showStatus(`Saved ${lines.length} Piped instance(s).`);
  } catch (err) {
    showStatus(`Invalid instances: ${String(err)}`, true);
  }
});

if (!isTauriEnv()) {
  showStatus("UI Preview Mode (Browser): Run the GitHub Actions Windows build to stream audio.");
}
