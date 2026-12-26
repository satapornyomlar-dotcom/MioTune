import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { onBackButtonPress, exit as exitApp } from "@tauri-apps/api/app";
import { check as checkDesktopUpdate, type Update } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";
import { openUrl } from "@tauri-apps/plugin-opener";

type BitrateQuality = "low" | "normal";
type SoundPreset = "off" | "clear" | "car" | "warm" | "custom";
type ActiveView =
  | "home"
  | "liked"
  | "results"
  | "upnext"
  | "playlists"
  | "playlist"
  | "artist"
  | "album";
type RepeatMode = "off" | "all" | "one";

interface Track {
  id: string;
  title: string;
  artist: string;
  artistId?: string;
  thumbnail: string;
  durationSecs: number;
  plays?: string;
}

interface ArtistSummary {
  id: string;
  name: string;
  subtitle: string;
  thumbnail: string;
}

interface AlbumSummary {
  id: string;
  title: string;
  subtitle: string;
  thumbnail: string;
}

interface SearchResponse {
  topArtist: ArtistSummary | null;
  artists: ArtistSummary[];
  songs: Track[];
}

interface ArtistPage {
  id: string;
  name: string;
  subscribers: string;
  thumbnail: string;
  shufflePlaylistId: string | null;
  radioPlaylistId: string | null;
  topSongsPlaylistId: string | null;
  topSongs: Track[];
  albums: AlbumSummary[];
  relatedArtists: ArtistSummary[];
}

interface AlbumPage {
  id: string;
  title: string;
  artist: string;
  year: string;
  thumbnail: string;
  tracks: Track[];
}

interface RadioChip {
  label: string;
  params: string;
}

interface RadioResponse {
  tracks: Track[];
  chips: RadioChip[];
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
  trending: Track[];
}

interface SavedPlaylist {
  id: string;
  name: string;
  tracks: Track[];
}

interface ImportedPlaylist {
  id: string;
  name: string;
  tracks: Track[];
}

interface CreatePlaylistResult {
  created: SavedPlaylist;
  playlists: SavedPlaylist[];
}

interface TogglePlaylistTrackResult {
  added: boolean;
  playlists: SavedPlaylist[];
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

interface ToggleLikeResult {
  liked: boolean;
  tracks: Track[];
}

interface PlayOptions {
  resetQueue?: boolean;
  fromAutoplay?: boolean;
}

interface AudioFxState {
  preset: SoundPreset;
  antiClip: boolean;
  bass: number;
  mid: number;
  treble: number;
}

const VOLUME_STORAGE_KEY = "miotune_volume_slider";
const LAST_TRACK_STORAGE_KEY = "miotune_last_track";
const AUDIO_FX_STORAGE_KEY = "miotune_audio_fx_v1";
const LITE_UI_STORAGE_KEY = "miotune_lite_ui_v1";

const SOUND_PRESETS: Record<
  Exclude<SoundPreset, "custom">,
  { bass: number; mid: number; treble: number; antiClip: boolean; desc: string }
> = {
  off: {
    bass: 0,
    mid: 0,
    treble: 0,
    antiClip: false,
    desc: "Original audio — zero extra CPU usage",
  },
  clear: {
    bass: -1,
    mid: 2,
    treble: 3,
    antiClip: true,
    desc: "Clear Vocal — boosts voice & highs, trims muddy bass",
  },
  car: {
    bass: -2,
    mid: 1,
    treble: 1,
    antiClip: true,
    desc: "Car Mode — trims door-rattling sub-bass + Anti-Clip ON",
  },
  warm: {
    bass: 3,
    mid: 0,
    treble: 1,
    antiClip: true,
    desc: "Warm Bass — fuller low-end with soft clip protection",
  },
};

const isTauriEnv = (): boolean =>
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

const isAndroidDevice = (): boolean =>
  /android/i.test(navigator.userAgent) ||
  new URLSearchParams(window.location.search).get("android") === "1";

const ANDROID_MODE = isAndroidDevice();
if (ANDROID_MODE) {
  document.body.classList.add("is-android");
}

const brandBtn = document.getElementById("brand-btn") as HTMLButtonElement;
const contentEl = document.querySelector(".content") as HTMLElement;
const searchForm = document.getElementById("search-form") as HTMLFormElement;
const searchInput = document.getElementById("search-input") as HTMLInputElement;
const suggestionsListEl = document.getElementById("suggestions-list") as HTMLDivElement;

const navHomeBtn = document.getElementById("nav-home") as HTMLButtonElement;
const navLikedBtn = document.getElementById("nav-liked") as HTMLButtonElement;
const navUpNextBtn = document.getElementById("nav-upnext") as HTMLButtonElement;
const navPlaylistsBtn = document.getElementById("nav-playlists") as HTMLButtonElement;
const navResultsBtn = document.getElementById("nav-results") as HTMLButtonElement;

const backBtn = document.getElementById("back-btn") as HTMLButtonElement;
const updateBanner = document.getElementById("update-banner") as HTMLDivElement;
const updateBannerText = document.getElementById("update-banner-text") as HTMLSpanElement;
const updateActionBtn = document.getElementById("update-action-btn") as HTMLButtonElement;
const updateDismissBtn = document.getElementById("update-dismiss-btn") as HTMLButtonElement;
const updateModal = document.getElementById("update-modal") as HTMLDivElement;
const updateModalTitle = document.getElementById("update-modal-title") as HTMLHeadingElement;
const updateModalDesc = document.getElementById("update-modal-desc") as HTMLParagraphElement;
const updateProgressWrap = document.getElementById("update-progress-wrap") as HTMLDivElement;
const updateProgressFill = document.getElementById("update-progress-fill") as HTMLDivElement;
const updateProgressLabel = document.getElementById("update-progress-label") as HTMLDivElement;
const updateModalLater = document.getElementById("update-modal-later") as HTMLButtonElement;
const updateModalConfirm = document.getElementById("update-modal-confirm") as HTMLButtonElement;

const statusBanner = document.getElementById("status-banner") as HTMLDivElement;
const toastEl = document.getElementById("toast") as HTMLDivElement;
const listHeading = document.getElementById("list-heading") as HTMLHeadingElement;
const radioChipsBar = document.getElementById("radio-chips-bar") as HTMLDivElement;
const mainViewEl = document.getElementById("main-view") as HTMLDivElement;

const likedToolbar = document.getElementById("liked-toolbar") as HTMLDivElement;
const likedPlayAllBtn = document.getElementById("liked-play-all") as HTMLButtonElement;
const likedShuffleAllBtn = document.getElementById("liked-shuffle-all") as HTMLButtonElement;

const playlistCreateBar = document.getElementById("playlist-create-bar") as HTMLFormElement;
const playlistNameInput = document.getElementById("playlist-name-input") as HTMLInputElement;

const bitrateLowBtn = document.getElementById("bitrate-low") as HTMLButtonElement;
const bitrateNormalBtn = document.getElementById("bitrate-normal") as HTMLButtonElement;

const audioEl = document.getElementById("audio-el") as HTMLAudioElement;
const progressWrap = document.getElementById("progress-wrap") as HTMLDivElement;
const seekTooltip = document.getElementById("seek-tooltip") as HTMLDivElement;
const seekBar = document.getElementById("seek-bar") as HTMLInputElement;
const volumeBar = document.getElementById("volume-bar") as HTMLInputElement;
const muteBtn = document.getElementById("mute-btn") as HTMLButtonElement;
const volIcon = document.getElementById("vol-icon") as unknown as SVGSVGElement;

const shuffleBtn = document.getElementById("shuffle-btn") as HTMLButtonElement;
const prevBtn = document.getElementById("prev-btn") as HTMLButtonElement;
const playBtn = document.getElementById("play-btn") as HTMLButtonElement;
const playIcon = document.getElementById("play-icon") as unknown as SVGSVGElement;
const nextBtn = document.getElementById("next-btn") as HTMLButtonElement;
const repeatBtn = document.getElementById("repeat-btn") as HTMLButtonElement;
const repeatIcon = document.getElementById("repeat-icon") as unknown as SVGSVGElement;
const timeDisplay = document.getElementById("time-display") as HTMLSpanElement;

const likeBtn = document.getElementById("like-btn") as HTMLButtonElement;
const likeIcon = document.getElementById("like-icon") as unknown as SVGSVGElement;
const likeLabel = document.getElementById("like-label") as HTMLSpanElement;
const addPlaylistBtn = document.getElementById("add-playlist-btn") as HTMLButtonElement;

const moreBtn = document.getElementById("more-btn") as HTMLButtonElement;
const morePopover = document.getElementById("more-popover") as HTMLDivElement;
const streamBadge = document.getElementById("stream-badge") as HTMLDivElement;
const popoverLikedBtn = document.getElementById("popover-liked-btn") as HTMLButtonElement;
const popoverSettingsBtn = document.getElementById("popover-settings-btn") as HTMLButtonElement;

const npThumb = document.getElementById("np-thumb") as HTMLImageElement;
const npTitle = document.getElementById("np-title") as HTMLDivElement;
const npArtistBtn = document.getElementById("np-artist") as HTMLButtonElement;

const trackMenu = document.getElementById("track-menu") as HTMLDivElement;
const tmPlayNext = document.getElementById("tm-play-next") as HTMLButtonElement;
const tmAddPlaylist = document.getElementById("tm-add-playlist") as HTMLButtonElement;
const tmToggleLike = document.getElementById("tm-toggle-like") as HTMLButtonElement;
const tmOpenArtist = document.getElementById("tm-open-artist") as HTMLButtonElement;

const playlistModal = document.getElementById("playlist-modal") as HTMLDivElement;
const plModalClose = document.getElementById("pl-modal-close") as HTMLButtonElement;
const plModalTrack = document.getElementById("pl-modal-track") as HTMLDivElement;
const plModalList = document.getElementById("pl-modal-list") as HTMLDivElement;
const plModalCreateForm = document.getElementById("pl-modal-create-form") as HTMLFormElement;
const plModalNewName = document.getElementById("pl-modal-new-name") as HTMLInputElement;

const settingsBtn = document.getElementById("settings-btn") as HTMLButtonElement;
const settingsModal = document.getElementById("settings-modal") as HTMLDivElement;
const settingsLiteBadge = document.getElementById("settings-lite-badge") as HTMLSpanElement;
const soundDescEl = document.getElementById("sound-desc") as HTMLDivElement;
const soundResetBtn = document.getElementById("sound-reset-btn") as HTMLButtonElement;
const soundPresetsEl = document.getElementById("sound-presets") as HTMLDivElement;
const toggleAntiClipBtn = document.getElementById("toggle-anticlip") as HTMLButtonElement;
const eqSummaryEl = document.getElementById("eq-summary") as HTMLSpanElement;
const eqBassSlider = document.getElementById("eq-bass") as HTMLInputElement;
const eqMidSlider = document.getElementById("eq-mid") as HTMLInputElement;
const eqTrebleSlider = document.getElementById("eq-treble") as HTMLInputElement;
const eqBassVal = document.getElementById("eq-bass-val") as HTMLSpanElement;
const eqMidVal = document.getElementById("eq-mid-val") as HTMLSpanElement;
const eqTrebleVal = document.getElementById("eq-treble-val") as HTMLSpanElement;
const toggleLiteUiBtn = document.getElementById("toggle-lite-ui") as HTMLButtonElement;
const advToggleBtn = document.getElementById("adv-toggle") as HTMLButtonElement;
const advToggleLabel = document.getElementById("adv-toggle-label") as HTMLSpanElement;
const advChevron = document.getElementById("adv-chevron") as HTMLSpanElement;
const advContent = document.getElementById("adv-content") as HTMLDivElement;
const updateStatusText = document.getElementById("update-status-text") as HTMLDivElement;
const checkUpdateBtn = document.getElementById("check-update-btn") as HTMLButtonElement;
const cacheStatsText = document.getElementById("cache-stats-text") as HTMLDivElement;
const clearCacheBtn = document.getElementById("clear-cache-btn") as HTMLButtonElement;
const instancesTextarea = document.getElementById("instances-textarea") as HTMLTextAreaElement;
const modalClose = document.getElementById("modal-close") as HTMLButtonElement;
const modalCancel = document.getElementById("modal-cancel") as HTMLButtonElement;
const modalSave = document.getElementById("modal-save") as HTMLButtonElement;

if (ANDROID_MODE) {
  searchInput.placeholder = "Search songs, artists...";
  advToggleLabel.textContent = "Advanced · Piped Fallback";
}

let quality: BitrateQuality = "normal";
let activeView: ActiveView = "home";
const viewHistory: ActiveView[] = [];
let repeatMode: RepeatMode = "off";
let shuffleEnabled = false;

let homeFeed: HomeFeed = { recent: [], top: [], recommended: [], trending: [] };
let likedTracks: Track[] = [];
let searchData: SearchResponse = { topArtist: null, artists: [], songs: [] };
let activeArtistPage: ArtistPage | null = null;
let artistShowingAllSongs = false;
let activeAlbumPage: AlbumPage | null = null;
let activePlaylistId: string | null = null;

let upNextQueue: Track[] = [];
let radioChips: RadioChip[] = [];
let activeRadioChipParams: string | null = null;
let radioSeedVideoId: string | null = null;

let playlists: SavedPlaylist[] = [];
let playedHistory: Track[] = [];
let currentTrack: Track | null = null;
let currentAudioLoaded = false;
let isSeeking = false;
let playRequestSeq = 0;
let consecutiveErrors = 0;
let recoveredTrackId: string | null = null;
const recentPlayedIds: string[] = [];

let trackMenuTarget: Track | null = null;
let trackMenuAnchor: HTMLElement | null = null;
let playlistModalTrack: Track | null = null;
let toastTimer: number | null = null;

let pendingDesktopUpdate: Update | null = null;
let pendingReleaseUpdate: ReleaseUpdateInfo | null = null;
let dismissedUpdateVersion: string | null = null;
let lastAutoUpdateCheckMs = 0;
let suggestions: string[] = [];
let activeSuggestionIdx = -1;
let suggestTimer: number | null = null;
let suggestSeq = 0;

function sliderToGain(sliderVal: number): number {
  const clamped = Math.min(1, Math.max(0, sliderVal));
  return Math.pow(clamped, 2.5);
}

function loadSavedSliderVolume(): number {
  try {
    const raw = localStorage.getItem(VOLUME_STORAGE_KEY);
    if (raw !== null) {
      const parsed = Number(raw);
      if (Number.isFinite(parsed) && parsed >= 0 && parsed <= 1) return parsed;
    }
  } catch {
    // Ignore
  }
  return 0.45;
}

let sliderVolume = loadSavedSliderVolume();
let lastNonZeroSlider = sliderVolume > 0 ? sliderVolume : 0.45;

/* ================= Sound Enhancement (Lazy Web Audio API) & Lite UI ================= */

function clampEqDb(val: unknown): number {
  const n = Math.round(Number(val));
  if (!Number.isFinite(n)) return 0;
  return Math.max(-6, Math.min(6, n));
}

function loadAudioFx(): AudioFxState {
  const defaults: AudioFxState = {
    preset: "off",
    antiClip: false,
    bass: 0,
    mid: 0,
    treble: 0,
  };
  try {
    const raw = localStorage.getItem(AUDIO_FX_STORAGE_KEY);
    if (!raw) return defaults;
    const parsed = JSON.parse(raw) as Partial<AudioFxState>;
    const validPresets: SoundPreset[] = ["off", "clear", "car", "warm", "custom"];
    const preset: SoundPreset =
      parsed.preset && validPresets.includes(parsed.preset) ? parsed.preset : "off";
    return {
      preset,
      antiClip: Boolean(parsed.antiClip),
      bass: clampEqDb(parsed.bass),
      mid: clampEqDb(parsed.mid),
      treble: clampEqDb(parsed.treble),
    };
  } catch {
    return defaults;
  }
}

function saveAudioFx(state: AudioFxState): void {
  try {
    localStorage.setItem(AUDIO_FX_STORAGE_KEY, JSON.stringify(state));
  } catch {
    // Ignore storage errors
  }
}

function loadLiteUi(): boolean {
  try {
    return localStorage.getItem(LITE_UI_STORAGE_KEY) === "1";
  } catch {
    return false;
  }
}

let audioFx: AudioFxState = loadAudioFx();
let liteUiEnabled: boolean = loadLiteUi();

let audioCtx: AudioContext | null = null;
let audioSourceNode: MediaElementAudioSourceNode | null = null;
let hpFilterNode: BiquadFilterNode | null = null;
let bassFilterNode: BiquadFilterNode | null = null;
let midFilterNode: BiquadFilterNode | null = null;
let trebleFilterNode: BiquadFilterNode | null = null;
let preampNode: GainNode | null = null;
let limiterNode: DynamicsCompressorNode | null = null;
let audioGraphUnavailable = false;

function isAudioFxActive(fx: AudioFxState): boolean {
  return (
    fx.preset !== "off" ||
    fx.antiClip ||
    fx.bass !== 0 ||
    fx.mid !== 0 ||
    fx.treble !== 0
  );
}

function fmtDb(v: number): string {
  return `${v > 0 ? "+" : ""}${v} dB`;
}

function syncAudioFxUi(): void {
  eqBassSlider.value = String(audioFx.bass);
  eqMidSlider.value = String(audioFx.mid);
  eqTrebleSlider.value = String(audioFx.treble);
  eqBassVal.textContent = fmtDb(audioFx.bass);
  eqMidVal.textContent = fmtDb(audioFx.mid);
  eqTrebleVal.textContent = fmtDb(audioFx.treble);
  eqSummaryEl.textContent = `${audioFx.bass > 0 ? "+" : ""}${audioFx.bass} / ${
    audioFx.mid > 0 ? "+" : ""
  }${audioFx.mid} / ${audioFx.treble > 0 ? "+" : ""}${audioFx.treble} dB`;

  toggleAntiClipBtn.setAttribute("aria-checked", String(audioFx.antiClip));

  const active = isAudioFxActive(audioFx);
  soundResetBtn.classList.toggle("hidden", !active);

  if (audioFx.preset === "custom") {
    soundDescEl.textContent = audioFx.antiClip
      ? "Custom EQ + Anti-Clip Limiter (real-time)"
      : "Custom EQ — live real-time tuning";
  } else {
    soundDescEl.textContent = SOUND_PRESETS[audioFx.preset].desc;
  }

  soundPresetsEl.querySelectorAll<HTMLButtonElement>(".preset-btn").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.preset === audioFx.preset);
  });
}

function ensureAudioGraph(): boolean {
  if (audioGraphUnavailable) return false;
  if (audioCtx && audioSourceNode) return true;

  try {
    const AudioCtxCtor =
      window.AudioContext ||
      (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!AudioCtxCtor) {
      audioGraphUnavailable = true;
      return false;
    }

    const ctx = new AudioCtxCtor();
    const src = ctx.createMediaElementSource(audioEl);

    const hp = ctx.createBiquadFilter();
    hp.type = "highpass";
    hp.frequency.value = 10;
    hp.Q.value = 0.7;

    const bass = ctx.createBiquadFilter();
    bass.type = "lowshelf";
    bass.frequency.value = 120;

    const mid = ctx.createBiquadFilter();
    mid.type = "peaking";
    mid.frequency.value = 1800;
    mid.Q.value = 0.9;

    const treble = ctx.createBiquadFilter();
    treble.type = "highshelf";
    treble.frequency.value = 6500;

    const preamp = ctx.createGain();
    preamp.gain.value = 1.0;

    const limiter = ctx.createDynamicsCompressor();
    limiter.threshold.value = 0;
    limiter.knee.value = 0;
    limiter.ratio.value = 1;
    limiter.attack.value = 0.003;
    limiter.release.value = 0.1;

    src.connect(hp);
    hp.connect(bass);
    bass.connect(mid);
    mid.connect(treble);
    treble.connect(preamp);
    preamp.connect(limiter);
    limiter.connect(ctx.destination);

    audioCtx = ctx;
    audioSourceNode = src;
    hpFilterNode = hp;
    bassFilterNode = bass;
    midFilterNode = mid;
    trebleFilterNode = treble;
    preampNode = preamp;
    limiterNode = limiter;
    return true;
  } catch {
    audioGraphUnavailable = true;
    return false;
  }
}

function resumeAudioCtxIfNeeded(): void {
  if (audioCtx && audioCtx.state === "suspended") {
    void audioCtx.resume().catch(() => {});
  }
}

function applyAudioFx(save = true, allowCreate = true): void {
  syncAudioFxUi();
  if (save) saveAudioFx(audioFx);

  const active = isAudioFxActive(audioFx);
  if (!active && !audioCtx) {
    // Pure zero-overhead path: AudioContext is never created when Off!
    return;
  }

  if (active && !audioCtx) {
    if (!allowCreate) return;
    if (!ensureAudioGraph()) return;
  }

  if (
    !audioCtx ||
    !hpFilterNode ||
    !bassFilterNode ||
    !midFilterNode ||
    !trebleFilterNode ||
    !preampNode ||
    !limiterNode
  ) {
    return;
  }

  const now = audioCtx.currentTime;
  const smooth = 0.02;

  const hpFreq =
    audioFx.preset === "car" ? 55 : audioFx.preset === "clear" ? 40 : 10;
  hpFilterNode.frequency.setTargetAtTime(hpFreq, now, smooth);
  bassFilterNode.gain.setTargetAtTime(audioFx.bass, now, smooth);
  midFilterNode.gain.setTargetAtTime(audioFx.mid, now, smooth);
  trebleFilterNode.gain.setTargetAtTime(audioFx.treble, now, smooth);

  // Automatic headroom trim prevents digital clipping when EQ bands are boosted
  const maxBoost = Math.max(0, audioFx.bass, audioFx.mid, audioFx.treble);
  let trimDb = 0;
  if (audioFx.antiClip) {
    trimDb = -Math.max(1.5, maxBoost * 0.75);
  } else if (maxBoost > 0) {
    trimDb = -(maxBoost * 0.6);
  }
  preampNode.gain.setTargetAtTime(Math.pow(10, trimDb / 20), now, smooth);

  if (audioFx.antiClip) {
    limiterNode.threshold.setTargetAtTime(-6, now, smooth);
    limiterNode.knee.setTargetAtTime(10, now, smooth);
    limiterNode.ratio.setTargetAtTime(10, now, smooth);
    limiterNode.attack.setTargetAtTime(0.003, now, smooth);
    limiterNode.release.setTargetAtTime(0.12, now, smooth);
  } else {
    limiterNode.threshold.setTargetAtTime(0, now, smooth);
    limiterNode.knee.setTargetAtTime(0, now, smooth);
    limiterNode.ratio.setTargetAtTime(1, now, smooth);
    limiterNode.attack.setTargetAtTime(0.003, now, smooth);
    limiterNode.release.setTargetAtTime(0.1, now, smooth);
  }

  resumeAudioCtxIfNeeded();
}

function applyLiteUi(enabled: boolean, save = true): void {
  liteUiEnabled = enabled;
  document.body.classList.toggle("lite-ui", enabled);
  toggleLiteUiBtn.setAttribute("aria-checked", String(enabled));
  settingsLiteBadge.classList.toggle("hidden", !enabled);
  if (save) {
    try {
      localStorage.setItem(LITE_UI_STORAGE_KEY, enabled ? "1" : "0");
    } catch {
      // Ignore storage errors
    }
  }
}

function applySliderVolume(val: number, save = true): void {
  if (ANDROID_MODE) {
    // On Android phones & car head units, keep internal WebView gain at 100%
    // so device hardware buttons & steering wheel controls manage full range.
    audioEl.muted = false;
    audioEl.volume = 1.0;
    return;
  }
  const clamped = Math.min(1, Math.max(0, val));
  sliderVolume = clamped;
  if (clamped > 0) lastNonZeroSlider = clamped;
  volumeBar.value = String(clamped);
  audioEl.muted = clamped === 0;
  audioEl.volume = sliderToGain(clamped);
  updateVolumeIcon();
  if (save) {
    try {
      localStorage.setItem(VOLUME_STORAGE_KEY, String(clamped));
    } catch {
      // Ignore
    }
  }
}

function saveLastTrack(track: Track): void {
  try {
    localStorage.setItem(LAST_TRACK_STORAGE_KEY, JSON.stringify(track));
  } catch {
    // Ignore
  }
}

function restoreLastTrack(): void {
  try {
    const raw = localStorage.getItem(LAST_TRACK_STORAGE_KEY);
    if (!raw) return;
    const saved = JSON.parse(raw) as Track;
    if (!saved || !saved.id || !saved.title) return;
    currentTrack = saved;
    currentAudioLoaded = false;
    npTitle.textContent = saved.title;
    updateNowPlayingArtistBtn(saved.artist, saved.artistId);
    if (saved.thumbnail) {
      npThumb.src = saved.thumbnail;
      npThumb.classList.remove("hidden");
    }
    timeDisplay.textContent = `0:00 / ${formatTime(saved.durationSecs)}`;
    if (saved.durationSecs > 0) {
      seekBar.max = String(saved.durationSecs);
      seekBar.value = "0";
      updateSeekFill(0, saved.durationSecs);
    }
    updateLikeButtonUi();
  } catch {
    // Ignore corrupt data
  }
}

function showToast(message: string): void {
  toastEl.textContent = message;
  toastEl.classList.remove("hidden");
  if (toastTimer !== null) window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => {
    toastEl.classList.add("hidden");
    toastTimer = null;
  }, 2200);
}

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

function updateSeekFill(current: number, duration: number): void {
  const pct = duration > 0 ? Math.min(100, Math.max(0, (current / duration) * 100)) : 0;
  seekBar.style.setProperty("--seek-pct", `${pct}%`);
}

function showStatus(message: string, isError = false): void {
  statusBanner.textContent = message;
  statusBanner.classList.remove("hidden", "error");
  if (isError) statusBanner.classList.add("error");
}

function hideStatus(): void {
  statusBanner.classList.add("hidden");
}

function isTrackLiked(id: string): boolean {
  return likedTracks.some((t) => t.id === id);
}

function updateLikeButtonUi(): void {
  const liked = currentTrack ? isTrackLiked(currentTrack.id) : false;
  likeBtn.classList.toggle("liked", liked);
  likeBtn.setAttribute("aria-pressed", String(liked));
  likeLabel.textContent = liked ? "Liked" : "Like";
  likeIcon.innerHTML = liked
    ? '<path d="M1 21h4V9H1v12zm22-11c0-1.1-.9-2-2-2h-6.31l.95-4.57.03-.32c0-.41-.17-.79-.44-1.06L14.17 1 7.59 7.59C7.22 7.95 7 8.45 7 9v10c0 1.1.9 2 2 2h9c.83 0 1.54-.5 1.84-1.22l3.02-7.05c.09-.23.14-.47.14-.73v-2z" />'
    : '<path d="M9 21h9c.83 0 1.54-.5 1.84-1.22l3.02-7.05c.09-.23.14-.47.14-.73v-2c0-1.1-.9-2-2-2h-6.31l.95-4.57.03-.32c0-.41-.17-.79-.44-1.06L14.17 1 7.58 7.59C7.22 7.95 7 8.45 7 9v10c0 1.1.9 2 2 2zM9 9l4.34-4.34L12 10h9v2l-3 7H9V9zM1 9h4v12H1z" />';
}

function updateVolumeIcon(): void {
  const muted = audioEl.muted || sliderVolume === 0;
  volIcon.innerHTML = muted
    ? '<path d="M16.5 12c0-1.77-1.02-3.29-2.5-4.03v2.21l2.45 2.45c.03-.2.05-.41.05-.63zm2.5 0c0 .94-.2 1.82-.54 2.64l1.51 1.51C20.63 14.91 21 13.5 21 12c0-4.28-2.99-7.86-7-8.77v2.06c2.89.86 5 3.54 5 6.71zM4.27 3 3 4.27 7.73 9H3v6h4l5 5v-6.73l4.25 4.25c-.67.52-1.42.93-2.25 1.18v2.06c1.38-.31 2.63-.95 3.69-1.81L19.73 21 21 19.73l-9-9L4.27 3zM12 4 9.91 6.09 12 8.18V4z" />'
    : '<path d="M3 9v6h4l5 5V4L7 9H3zm13.5 3A4.5 4.5 0 0 0 14 7.97v8.05c1.48-.73 2.5-2.25 2.5-4.02zM14 3.23v2.06c2.89.86 5 3.54 5 6.71s-2.11 5.85-5 6.71v2.06c4.01-.91 7-4.49 7-8.77s-2.99-7.86-7-8.77z" />';
}

function updateRepeatUi(): void {
  repeatBtn.classList.toggle("active", repeatMode !== "off");
  repeatBtn.title =
    repeatMode === "off"
      ? "Repeat: Off"
      : repeatMode === "all"
      ? "Repeat: All"
      : "Repeat: One";
  repeatIcon.innerHTML =
    repeatMode === "one"
      ? '<path d="M7 7h10v3l4-4-4-4v3H5v6h2V7zm10 10H7v-3l-4 4 4 4v-3h12v-6h-2v4zm-4-2V9h-1l-2 1v1h1.5v4H13z" />'
      : '<path d="M7 7h10v3l4-4-4-4v3H5v6h2V7zm10 10H7v-3l-4 4 4 4v-3h12v-6h-2v4z" />';
}

function shuffleArray<T>(arr: T[]): T[] {
  const copy = arr.slice();
  for (let i = copy.length - 1; i > 0; i--) {
    const j = Math.floor(Math.random() * (i + 1));
    const tmp = copy[i];
    copy[i] = copy[j];
    copy[j] = tmp;
  }
  return copy;
}

function smartShuffleTracks(tracks: Track[]): Track[] {
  const head = shuffleArray(tracks.slice(0, 15));
  const tail = shuffleArray(tracks.slice(15));
  return head.concat(tail);
}

function isTopLevelView(view: ActiveView): boolean {
  return (
    view === "home" ||
    view === "liked" ||
    view === "upnext" ||
    view === "playlists" ||
    view === "results"
  );
}

function navigateTo(view: ActiveView, pushHistory = true): void {
  closeTrackMenu();
  morePopover.classList.add("hidden");
  if (isTopLevelView(view)) {
    viewHistory.length = 0;
  } else if (pushHistory && activeView !== view) {
    viewHistory.push(activeView);
    if (viewHistory.length > 20) viewHistory.shift();
  }
  activeView = view;
  contentEl.scrollTop = 0;
  renderView();
}

function navigateBack(): void {
  closeTrackMenu();
  morePopover.classList.add("hidden");
  const prev = viewHistory.pop() || "home";
  activeView = prev;
  contentEl.scrollTop = 0;
  renderView();
}

backBtn.addEventListener("click", navigateBack);

/* ================= Quiet In-App Updater with Real-time Progress ================= */

function showUpdatePopup(version: string, buttonLabel: string, notes?: string): void {
  if (dismissedUpdateVersion === version) return;
  updateModalTitle.textContent = `MioTune v${version} is ready!`;
  updateModalDesc.textContent =
    notes && notes.trim().length > 0
      ? notes.trim().slice(0, 180)
      : "A new version of MioTune is available. Update now for the latest improvements.";
  updateProgressWrap.classList.add("hidden");
  updateProgressFill.style.width = "0%";
  updateProgressLabel.textContent = "0%";
  updateModalConfirm.textContent = buttonLabel;
  updateModalConfirm.disabled = false;
  updateModalLater.disabled = false;
  updateModal.classList.remove("hidden");
}

async function runUpdateCheck(manual = false): Promise<void> {
  if (!isTauriEnv()) {
    if (manual) updateStatusText.textContent = "Available inside installed app only";
    return;
  }
  const now = Date.now();
  if (!manual && now - lastAutoUpdateCheckMs < 110_000) {
    return;
  }
  lastAutoUpdateCheckMs = now;

  if (manual) {
    dismissedUpdateVersion = null;
    updateStatusText.textContent = "Checking for updates...";
  }

  if (!ANDROID_MODE) {
    try {
      const update = await checkDesktopUpdate();
      if (update) {
        pendingDesktopUpdate = update;
        pendingReleaseUpdate = null;
        updateBannerText.textContent = `MioTune v${update.version} is available!`;
        updateActionBtn.textContent = "Update & Restart";
        updateBanner.classList.remove("hidden");
        updateStatusText.textContent = `Update v${update.version} ready to install`;
        checkUpdateBtn.textContent = "Update & Restart";
        checkUpdateBtn.classList.add("active");
        showUpdatePopup(update.version, "Update & Restart", update.body);
        return;
      }
    } catch {
      // Fallback
    }
  }

  try {
    const info = await invoke<ReleaseUpdateInfo>("check_release_update");
    if (info.hasUpdate) {
      pendingReleaseUpdate = info;
      pendingDesktopUpdate = null;
      const label = ANDROID_MODE && info.apkUrl ? "Download APK" : "Download Update";
      updateBannerText.textContent = `MioTune v${info.latestVersion} is available!`;
      updateActionBtn.textContent = label;
      updateBanner.classList.remove("hidden");
      updateStatusText.textContent = `New version v${info.latestVersion} available`;
      checkUpdateBtn.textContent = label;
      checkUpdateBtn.classList.add("active");
      showUpdatePopup(info.latestVersion, label, info.notes);
    } else if (manual) {
      updateStatusText.textContent = `You're up to date (v${info.currentVersion})`;
    }
  } catch (err) {
    if (manual) updateStatusText.textContent = `Check failed: ${String(err)}`;
  }
}

async function performPendingUpdate(): Promise<void> {
  if (pendingDesktopUpdate) {
    settingsModal.classList.add("hidden");
    updateModal.classList.remove("hidden");
    updateActionBtn.disabled = true;
    checkUpdateBtn.disabled = true;
    updateModalConfirm.disabled = true;
    updateModalLater.disabled = true;
    updateActionBtn.textContent = "Updating...";
    checkUpdateBtn.textContent = "Updating...";
    updateModalConfirm.textContent = "Downloading...";
    updateModalDesc.textContent = "Downloading update in the background...";
    updateProgressWrap.classList.remove("hidden");
    updateProgressFill.style.width = "0%";
    updateProgressLabel.textContent = "Starting download...";

    let totalBytes = 0;
    let downloadedBytes = 0;

    try {
      await pendingDesktopUpdate.downloadAndInstall((event) => {
        if (event.event === "Started") {
          totalBytes = event.data.contentLength || 0;
          downloadedBytes = 0;
          updateProgressLabel.textContent =
            totalBytes > 0 ? `0.0 MB / ${formatMb(totalBytes)} (0%)` : "Downloading...";
        } else if (event.event === "Progress") {
          downloadedBytes += event.data.chunkLength;
          if (totalBytes > 0) {
            const pct = Math.min(100, Math.round((downloadedBytes / totalBytes) * 100));
            updateProgressFill.style.width = `${pct}%`;
            updateProgressLabel.textContent = `${formatMb(downloadedBytes)} / ${formatMb(totalBytes)} (${pct}%)`;
          } else {
            updateProgressLabel.textContent = `Downloaded ${formatMb(downloadedBytes)}`;
          }
        } else if (event.event === "Finished") {
          updateProgressFill.style.width = "100%";
          updateModalConfirm.textContent = "Installing...";
          updateModalDesc.textContent = "Installing quietly... MioTune will restart automatically.";
          updateProgressLabel.textContent = "100% — Installing...";
        }
      });
      await relaunch();
    } catch (err) {
      updateActionBtn.disabled = false;
      checkUpdateBtn.disabled = false;
      updateModalConfirm.disabled = false;
      updateModalLater.disabled = false;
      updateActionBtn.textContent = "Retry Update";
      checkUpdateBtn.textContent = "Retry Update";
      updateModalConfirm.textContent = "Retry Update";
      updateModalDesc.textContent = `Auto-update failed: ${String(err)}`;
      showStatus(`Auto-update failed: ${String(err)}`, true);
    }
    return;
  }

  if (pendingReleaseUpdate) {
    updateModal.classList.add("hidden");
    const targetUrl =
      (ANDROID_MODE ? pendingReleaseUpdate.apkUrl : pendingReleaseUpdate.exeUrl) ||
      pendingReleaseUpdate.releaseUrl;
    if (targetUrl) {
      try {
        await openUrl(targetUrl);
      } catch {
        window.open(targetUrl, "_blank");
      }
    }
  }
}

updateModalLater.addEventListener("click", () => {
  dismissedUpdateVersion =
    pendingDesktopUpdate?.version || pendingReleaseUpdate?.latestVersion || null;
  updateModal.classList.add("hidden");
});
updateModalConfirm.addEventListener("click", () => void performPendingUpdate());
updateDismissBtn.addEventListener("click", () => updateBanner.classList.add("hidden"));
updateActionBtn.addEventListener("click", () => void performPendingUpdate());
checkUpdateBtn.addEventListener("click", () => {
  if (pendingDesktopUpdate || pendingReleaseUpdate) void performPendingUpdate();
  else void runUpdateCheck(true);
});

/* ================= Add-to-Playlist Modal & Track Quick Menu ================= */

function closeTrackMenu(): void {
  trackMenu.classList.add("hidden");
  trackMenuTarget = null;
  trackMenuAnchor = null;
}

function openTrackMenu(track: Track, anchor: HTMLElement): void {
  // Tapping the same ⋮ button toggles the menu closed cleanly
  if (!trackMenu.classList.contains("hidden") && trackMenuAnchor === anchor) {
    closeTrackMenu();
    return;
  }

  morePopover.classList.add("hidden");
  trackMenuTarget = track;
  trackMenuAnchor = anchor;
  tmToggleLike.textContent = isTrackLiked(track.id) ? "Remove Like" : "Like";
  tmOpenArtist.classList.toggle("hidden", !track.artistId);

  trackMenu.classList.remove("hidden");
  const rect = anchor.getBoundingClientRect();
  const menuWidth = trackMenu.offsetWidth || 184;
  const menuHeight = trackMenu.offsetHeight || (track.artistId ? 160 : 124);
  const playerBarHeight =
    (document.querySelector(".player-bar") as HTMLElement | null)?.offsetHeight || 78;
  const maxBottom = window.innerHeight - playerBarHeight - 8;

  const left = Math.max(8, Math.min(window.innerWidth - menuWidth - 8, rect.right - menuWidth));
  const top =
    rect.bottom + menuHeight + 6 > maxBottom
      ? Math.max(8, rect.top - menuHeight - 6)
      : rect.bottom + 6;

  trackMenu.style.left = `${left}px`;
  trackMenu.style.top = `${top}px`;
}

function renderPlaylistModal(): void {
  const track = playlistModalTrack;
  if (!track) return;

  plModalTrack.textContent = `${track.title} — ${track.artist}`;
  plModalList.innerHTML = "";

  if (playlists.length === 0) {
    const note = document.createElement("div");
    note.className = "modal-desc";
    note.style.marginBottom = "4px";
    note.textContent = "No playlists yet — name your first playlist below to create it and add this song:";
    plModalList.appendChild(note);
    window.setTimeout(() => plModalNewName.focus(), 40);
    return;
  }

  for (const pl of playlists) {
    const exists = pl.tracks.some((t) => t.id === track.id);
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "pl-check-row";
    if (exists) btn.classList.add("checked");

    const nameSpan = document.createElement("span");
    nameSpan.textContent = `${pl.name} (${pl.tracks.length})`;
    const badge = document.createElement("span");
    badge.className = "pl-check-badge";
    badge.textContent = exists ? "✓ Added" : "+ Add";

    btn.appendChild(nameSpan);
    btn.appendChild(badge);
    btn.addEventListener("click", () => void handleToggleTrackInPlaylist(pl.id, pl.name, track));
    plModalList.appendChild(btn);
  }
}

async function openPlaylistModal(track: Track): Promise<void> {
  playlistModalTrack = track;
  plModalNewName.value = "";
  if (isTauriEnv()) {
    await refreshPlaylists();
  }
  renderPlaylistModal();
  playlistModal.classList.remove("hidden");
}

function closePlaylistModal(): void {
  playlistModal.classList.add("hidden");
  playlistModalTrack = null;
}

async function handleCreatePlaylist(name: string, initialTrack: Track | null): Promise<void> {
  const trimmed = name.trim();
  if (!trimmed) return;

  if (!isTauriEnv()) {
    const created: SavedPlaylist = {
      id: `pl_${Date.now()}`,
      name: trimmed,
      tracks: initialTrack ? [initialTrack] : [],
    };
    playlists = [created, ...playlists];
    showToast(initialTrack ? `Created "${trimmed}" & added song` : `Created playlist "${trimmed}"`);
    if (playlistModalTrack) renderPlaylistModal();
    renderView();
    return;
  }

  try {
    const res = await invoke<CreatePlaylistResult>("create_playlist", {
      name: trimmed,
      initialTrack,
    });
    playlists = res.playlists;
    showToast(
      initialTrack
        ? `Created "${res.created.name}" & added song`
        : `Created playlist "${res.created.name}"`
    );
    if (playlistModalTrack) {
      closePlaylistModal();
    }
    renderView();
  } catch (err) {
    showStatus(`Failed to create playlist: ${String(err)}`, true);
  }
}

async function handleToggleTrackInPlaylist(
  playlistId: string,
  playlistName: string,
  track: Track
): Promise<void> {
  if (!isTauriEnv()) {
    const pl = playlists.find((p) => p.id === playlistId);
    if (!pl) return;
    const idx = pl.tracks.findIndex((t) => t.id === track.id);
    if (idx >= 0) {
      pl.tracks.splice(idx, 1);
      showToast(`Removed from "${playlistName}"`);
    } else {
      pl.tracks.push(track);
      showToast(`Added to "${playlistName}"`);
    }
    renderPlaylistModal();
    renderView();
    return;
  }

  try {
    const res = await invoke<TogglePlaylistTrackResult>("toggle_track_in_playlist", {
      playlistId,
      track,
    });
    playlists = res.playlists;
    showToast(res.added ? `Added to "${playlistName}"` : `Removed from "${playlistName}"`);
    renderPlaylistModal();
    if (activeView === "playlists" || activeView === "playlist") {
      renderView();
    }
  } catch (err) {
    showStatus(`Playlist update failed: ${String(err)}`, true);
  }
}

plModalClose.addEventListener("click", closePlaylistModal);
playlistModal.addEventListener("click", (e) => {
  if (e.target === playlistModal) closePlaylistModal();
});
plModalCreateForm.addEventListener("submit", (e) => {
  e.preventDefault();
  const name = plModalNewName.value;
  plModalNewName.value = "";
  void handleCreatePlaylist(name, playlistModalTrack);
});

tmPlayNext.addEventListener("click", () => {
  if (trackMenuTarget) {
    const t = trackMenuTarget;
    upNextQueue = [t, ...upNextQueue.filter((x) => x.id !== t.id)];
    showToast(`Will play next: ${t.title}`);
    if (activeView === "upnext") renderView();
  }
  closeTrackMenu();
});

tmAddPlaylist.addEventListener("click", () => {
  const t = trackMenuTarget;
  closeTrackMenu();
  if (t) void openPlaylistModal(t);
});

tmToggleLike.addEventListener("click", () => {
  const t = trackMenuTarget;
  closeTrackMenu();
  if (t) void toggleLikeForTrack(t);
});

tmOpenArtist.addEventListener("click", () => {
  const aid = trackMenuTarget?.artistId;
  closeTrackMenu();
  if (aid) void openArtistPage(aid);
});

/* ================= Rendering ================= */

function setPlayIcon(isPlaying: boolean): void {
  playIcon.innerHTML = isPlaying
    ? '<path d="M6 19h4V5H6v14zm8-14v14h4V5h-4z" />'
    : '<path d="M8 5v14l11-7z" />';
}

async function openArtistPage(artistId: string): Promise<void> {
  if (!artistId || !isTauriEnv()) return;
  showStatus("Loading artist...");
  try {
    activeArtistPage = await invoke<ArtistPage>("get_artist_page", { artistId });
    artistShowingAllSongs = false;
    hideStatus();
    navigateTo("artist");
  } catch (err) {
    showStatus(`Failed to load artist: ${String(err)}`, true);
  }
}

async function openAlbumPage(albumId: string): Promise<void> {
  if (!albumId || !isTauriEnv()) return;
  showStatus("Loading album...");
  try {
    activeAlbumPage = await invoke<AlbumPage>("get_album_page", { albumId });
    hideStatus();
    navigateTo("album");
  } catch (err) {
    showStatus(`Failed to load album: ${String(err)}`, true);
  }
}

function syncPlayingRowHighlight(): void {
  const activeId = currentTrack?.id ?? null;
  const rows = mainViewEl.querySelectorAll<HTMLElement>(".track-row[data-track-id]");
  rows.forEach((row) => {
    row.classList.toggle("playing", activeId !== null && row.dataset.trackId === activeId);
  });
}

function createTrackRow(
  track: Track,
  onClick?: () => void,
  extraRemoveAction?: () => void
): HTMLDivElement {
  const row = document.createElement("div");
  row.className = "track-row";
  row.dataset.trackId = track.id;
  row.setAttribute("role", "button");
  row.tabIndex = 0;
  if (currentTrack && currentTrack.id === track.id) {
    row.classList.add("playing");
  }

  const img = document.createElement("img");
  img.className = "track-thumb";
  img.src = track.thumbnail || "";
  img.alt = "";
  img.loading = "lazy";
  img.decoding = "async";

  const info = document.createElement("div");
  info.className = "track-info";

  const title = document.createElement("div");
  title.className = "track-title";
  title.textContent = track.title;

  const artistLine = document.createElement("div");
  artistLine.className = "track-artist";
  if (track.artistId) {
    const artistSpan = document.createElement("span");
    artistSpan.className = "artist-link";
    artistSpan.textContent = track.artist;
    artistSpan.addEventListener("click", (e) => {
      e.stopPropagation();
      if (track.artistId) void openArtistPage(track.artistId);
    });
    artistLine.appendChild(artistSpan);
    if (track.plays) artistLine.appendChild(document.createTextNode(` • ${track.plays}`));
  } else {
    artistLine.textContent = track.plays ? `${track.artist} • ${track.plays}` : track.artist;
  }

  info.appendChild(title);
  info.appendChild(artistLine);

  row.appendChild(img);
  row.appendChild(info);

  if (track.durationSecs > 0) {
    const dur = document.createElement("span");
    dur.className = "track-duration";
    dur.textContent = formatTime(track.durationSecs);
    row.appendChild(dur);
  }

  if (extraRemoveAction) {
    const rmBtn = document.createElement("button");
    rmBtn.type = "button";
    rmBtn.className = "btn-icon row-action-btn";
    rmBtn.title = "Remove from playlist";
    rmBtn.setAttribute("aria-label", "Remove from playlist");
    rmBtn.textContent = "✕";
    rmBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      extraRemoveAction();
    });
    row.appendChild(rmBtn);
  } else {
    const menuBtn = document.createElement("button");
    menuBtn.type = "button";
    menuBtn.className = "btn-icon row-action-btn";
    menuBtn.title = "Track options";
    menuBtn.setAttribute("aria-label", "Track options");
    menuBtn.innerHTML =
      '<svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor"><path d="M12 8c1.1 0 2-.9 2-2s-.9-2-2-2-2 .9-2 2 .9 2 2 2zm0 2c-1.1 0-2 .9-2 2s.9 2 2 2 2-.9 2-2-.9-2-2-2zm0 6c-1.1 0-2 .9-2 2s.9 2 2 2 2-.9 2-2-.9-2-2-2z"/></svg>';
    menuBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      openTrackMenu(track, menuBtn);
    });
    row.appendChild(menuBtn);
  }

  const activate = () => {
    if (onClick) onClick();
    else void playTrack(track, { resetQueue: true });
  };

  row.addEventListener("click", activate);
  row.addEventListener("keydown", (e) => {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      activate();
    }
  });

  return row;
}

function renderEmpty(icon: string, title: string, sub: string): void {
  const empty = document.createElement("div");
  empty.className = "empty-state";
  empty.innerHTML = `<div class="empty-icon">${icon}</div><p class="empty-title">${title}</p><p class="empty-sub">${sub}</p>`;
  mainViewEl.appendChild(empty);
}

function renderRadioChips(): void {
  radioChipsBar.innerHTML = "";
  if (activeView !== "upnext" || radioChips.length === 0) {
    radioChipsBar.classList.add("hidden");
    return;
  }

  for (const chip of radioChips) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "chip-btn";
    if (
      (activeRadioChipParams === null && chip.label.toLowerCase() === "all") ||
      activeRadioChipParams === chip.params
    ) {
      btn.classList.add("active");
    }
    btn.textContent = chip.label;
    btn.addEventListener("click", () => void applyRadioChip(chip));
    radioChipsBar.appendChild(btn);
  }
  radioChipsBar.classList.remove("hidden");
}

async function applyRadioChip(chip: RadioChip): Promise<void> {
  if (!radioSeedVideoId || !isTauriEnv()) return;
  activeRadioChipParams = chip.label.toLowerCase() === "all" ? null : chip.params;
  renderRadioChips();
  showStatus(`Tuning Up Next to "${chip.label}"...`);
  try {
    const radio = await invoke<RadioResponse>("get_radio_queue", {
      videoId: radioSeedVideoId,
      playlistId: null,
      chipParams: chip.params,
    });
    const seen = new Set<string>(recentPlayedIds);
    if (currentTrack) seen.add(currentTrack.id);
    let fresh = radio.tracks.filter((t) => !seen.has(t.id));
    if (fresh.length === 0) fresh = radio.tracks.filter((t) => t.id !== currentTrack?.id);
    upNextQueue = shuffleEnabled ? smartShuffleTracks(fresh) : fresh;
    hideStatus();
    renderView();
    if (upNextQueue[0]) {
      void invoke<boolean>("prefetch_track", { videoId: upNextQueue[0].id, quality }).catch(() => {});
    }
  } catch (err) {
    showStatus(`Failed to update radio: ${String(err)}`, true);
  }
}

function renderView(): void {
  navHomeBtn.classList.toggle("active", activeView === "home");
  navLikedBtn.classList.toggle("active", activeView === "liked");
  navUpNextBtn.classList.toggle("active", activeView === "upnext");
  navPlaylistsBtn.classList.toggle(
    "active",
    activeView === "playlists" || activeView === "playlist"
  );
  navResultsBtn.classList.toggle("active", activeView === "results");
  navResultsBtn.classList.toggle(
    "hidden",
    searchData.songs.length === 0 && !searchData.topArtist && activeView !== "results"
  );

  const showBack =
    activeView === "artist" || activeView === "album" || activeView === "playlist";
  backBtn.classList.toggle("hidden", !showBack);

  likedToolbar.classList.toggle("hidden", activeView !== "liked" || likedTracks.length === 0);
  playlistCreateBar.classList.toggle("hidden", activeView !== "playlists");
  renderRadioChips();

  mainViewEl.innerHTML = "";

  if (activeView === "home") {
    listHeading.textContent = "Home";
    const hasAny =
      homeFeed.top.length > 0 ||
      homeFeed.recommended.length > 0 ||
      homeFeed.trending.length > 0;

    if (!hasAny) {
      renderEmpty(
        "♪",
        "Audio-only. Zero clutter.",
        "Search a song or artist above to start listening."
      );
      return;
    }

    if (homeFeed.top.length > 0) {
      const h = document.createElement("div");
      h.className = "sub-heading";
      h.textContent = "Listen Again";
      mainViewEl.appendChild(h);
      const list = document.createElement("div");
      list.className = "track-list";
      for (const t of homeFeed.top) list.appendChild(createTrackRow(t));
      mainViewEl.appendChild(list);
    }

    if (homeFeed.recommended.length > 0) {
      const h = document.createElement("div");
      h.className = "sub-heading";
      h.textContent = "Recommended For You";
      mainViewEl.appendChild(h);
      const list = document.createElement("div");
      list.className = "track-list";
      for (const t of homeFeed.recommended) list.appendChild(createTrackRow(t));
      mainViewEl.appendChild(list);
    }

    if (homeFeed.trending.length > 0) {
      const h = document.createElement("div");
      h.className = "sub-heading";
      h.textContent = "Trending in Thailand";
      mainViewEl.appendChild(h);
      const list = document.createElement("div");
      list.className = "track-list";
      for (const t of homeFeed.trending) list.appendChild(createTrackRow(t));
      mainViewEl.appendChild(list);
    }
    return;
  }

  if (activeView === "liked") {
    listHeading.textContent = `Liked Songs (${likedTracks.length})`;
    if (likedTracks.length === 0) {
      renderEmpty(
        "👍",
        "No liked songs yet",
        "Press the Like button on the bottom player bar to save your favorite tracks here."
      );
      return;
    }
    const list = document.createElement("div");
    list.className = "track-list";
    likedTracks.forEach((t, idx) => {
      list.appendChild(
        createTrackRow(t, () => {
          const rest = likedTracks.slice(idx + 1);
          upNextQueue = shuffleEnabled ? shuffleArray(rest) : rest;
          void playTrack(t, { resetQueue: false });
        })
      );
    });
    mainViewEl.appendChild(list);
    return;
  }

  if (activeView === "results") {
    listHeading.textContent = searchData.songs.length > 0 ? "Search Results" : "Search Music";

    if (!searchData.topArtist && searchData.songs.length === 0) {
      renderEmpty("⌕", "No search results yet", "Type a song or artist in the search bar above.");
      return;
    }

    if (searchData.topArtist) {
      const artist = searchData.topArtist;
      const h = document.createElement("div");
      h.className = "sub-heading";
      h.textContent = "Top Result";
      mainViewEl.appendChild(h);

      const card = document.createElement("button");
      card.type = "button";
      card.className = "top-artist-card";
      card.innerHTML = `<img class="top-artist-avatar" src="${artist.thumbnail}" alt="" loading="lazy" decoding="async" /><div><div class="top-artist-name"></div><div class="top-artist-sub"></div></div>`;
      (card.querySelector(".top-artist-name") as HTMLDivElement).textContent = artist.name;
      (card.querySelector(".top-artist-sub") as HTMLDivElement).textContent =
        artist.subtitle || "Artist";
      card.addEventListener("click", () => void openArtistPage(artist.id));
      mainViewEl.appendChild(card);
    }

    if (searchData.songs.length > 0) {
      const h = document.createElement("div");
      h.className = "sub-heading";
      h.textContent = `Songs (${searchData.songs.length})`;
      mainViewEl.appendChild(h);

      const list = document.createElement("div");
      list.className = "track-list";
      for (const t of searchData.songs) {
        list.appendChild(createTrackRow(t, () => void playTrack(t, { resetQueue: true })));
      }
      mainViewEl.appendChild(list);
    }
    return;
  }

  if (activeView === "artist" && activeArtistPage) {
    const artist = activeArtistPage;
    listHeading.textContent = artist.name;

    const hero = document.createElement("div");
    hero.className = "hero-banner";
    const img = document.createElement("img");
    img.className = "hero-img circle";
    img.src = artist.thumbnail || "";
    img.alt = "";

    const meta = document.createElement("div");
    meta.className = "hero-meta";
    const title = document.createElement("div");
    title.className = "hero-title";
    title.textContent = artist.name;
    const sub = document.createElement("div");
    sub.className = "hero-sub";
    sub.textContent = artist.subscribers ? `${artist.subscribers} subscribers` : "Artist";

    const actions = document.createElement("div");
    actions.className = "hero-actions";

    const shufflePlayBtn = document.createElement("button");
    shufflePlayBtn.type = "button";
    shufflePlayBtn.className = "pill-btn active";
    shufflePlayBtn.textContent = "Shuffle";
    shufflePlayBtn.addEventListener("click", () => void playArtistRadio(artist, true));

    const mixBtn = document.createElement("button");
    mixBtn.type = "button";
    mixBtn.className = "pill-btn outline";
    mixBtn.textContent = "Mix";
    mixBtn.addEventListener("click", () => void playArtistRadio(artist, false));

    actions.appendChild(shufflePlayBtn);
    actions.appendChild(mixBtn);
    meta.appendChild(title);
    meta.appendChild(sub);
    meta.appendChild(actions);
    hero.appendChild(img);
    hero.appendChild(meta);
    mainViewEl.appendChild(hero);

    if (artist.topSongs.length > 0) {
      const rowHead = document.createElement("div");
      rowHead.className = "sub-heading-row";
      const h = document.createElement("div");
      h.className = "sub-heading";
      h.textContent = "Top songs";
      rowHead.appendChild(h);

      if (artist.topSongsPlaylistId && !artistShowingAllSongs) {
        const showAll = document.createElement("button");
        showAll.type = "button";
        showAll.className = "pill-btn outline";
        showAll.textContent = "Show all";
        showAll.addEventListener("click", async () => {
          if (!artist.topSongsPlaylistId) return;
          showStatus("Loading all top songs...");
          try {
            const pl = await invoke<ImportedPlaylist>("get_playlist_tracks", {
              playlistId: artist.topSongsPlaylistId,
            });
            if (pl.tracks.length > 0) {
              artist.topSongs = pl.tracks;
              artistShowingAllSongs = true;
              renderView();
            }
            hideStatus();
          } catch (err) {
            showStatus(`Failed to load all songs: ${String(err)}`, true);
          }
        });
        rowHead.appendChild(showAll);
      }

      mainViewEl.appendChild(rowHead);

      const list = document.createElement("div");
      list.className = "track-list";
      artist.topSongs.forEach((t, idx) => {
        list.appendChild(
          createTrackRow(t, () => {
            upNextQueue = artist.topSongs.slice(idx + 1);
            void playTrack(t, { resetQueue: false });
          })
        );
      });
      mainViewEl.appendChild(list);
    }

    if (artist.albums.length > 0) {
      const h = document.createElement("div");
      h.className = "sub-heading";
      h.textContent = "Albums & Singles";
      mainViewEl.appendChild(h);

      const grid = document.createElement("div");
      grid.className = "card-grid";
      for (const alb of artist.albums) {
        const card = document.createElement("button");
        card.type = "button";
        card.className = "media-card";
        card.innerHTML = `<img class="media-card-img" src="${alb.thumbnail}" alt="" loading="lazy" decoding="async" /><div class="media-card-title"></div><div class="media-card-sub"></div>`;
        (card.querySelector(".media-card-title") as HTMLDivElement).textContent = alb.title;
        (card.querySelector(".media-card-sub") as HTMLDivElement).textContent = alb.subtitle;
        card.addEventListener("click", () => void openAlbumPage(alb.id));
        grid.appendChild(card);
      }
      mainViewEl.appendChild(grid);
    }

    if (artist.relatedArtists.length > 0) {
      const h = document.createElement("div");
      h.className = "sub-heading";
      h.textContent = "Fans might also like";
      mainViewEl.appendChild(h);

      const grid = document.createElement("div");
      grid.className = "card-grid";
      for (const rel of artist.relatedArtists) {
        const card = document.createElement("button");
        card.type = "button";
        card.className = "media-card";
        card.innerHTML = `<img class="media-card-img circle" src="${rel.thumbnail}" alt="" loading="lazy" decoding="async" /><div class="media-card-title"></div><div class="media-card-sub"></div>`;
        (card.querySelector(".media-card-title") as HTMLDivElement).textContent = rel.name;
        (card.querySelector(".media-card-sub") as HTMLDivElement).textContent = rel.subtitle;
        card.addEventListener("click", () => void openArtistPage(rel.id));
        grid.appendChild(card);
      }
      mainViewEl.appendChild(grid);
    }
    return;
  }

  if (activeView === "album" && activeAlbumPage) {
    const alb = activeAlbumPage;
    listHeading.textContent = alb.title;

    const hero = document.createElement("div");
    hero.className = "hero-banner";
    const img = document.createElement("img");
    img.className = "hero-img";
    img.src = alb.thumbnail || "";
    img.alt = "";

    const meta = document.createElement("div");
    meta.className = "hero-meta";
    const title = document.createElement("div");
    title.className = "hero-title";
    title.textContent = alb.title;
    const sub = document.createElement("div");
    sub.className = "hero-sub";
    sub.textContent = alb.year
      ? `${alb.artist} • ${alb.year} • ${alb.tracks.length} songs`
      : `${alb.artist} • ${alb.tracks.length} songs`;

    const actions = document.createElement("div");
    actions.className = "hero-actions";

    const playBtnEl = document.createElement("button");
    playBtnEl.type = "button";
    playBtnEl.className = "pill-btn active";
    playBtnEl.textContent = "Play All";
    playBtnEl.addEventListener("click", () => {
      if (alb.tracks.length === 0) return;
      upNextQueue = alb.tracks.slice(1);
      void playTrack(alb.tracks[0], { resetQueue: false });
    });

    const shufBtnEl = document.createElement("button");
    shufBtnEl.type = "button";
    shufBtnEl.className = "pill-btn outline";
    shufBtnEl.textContent = "Shuffle";
    shufBtnEl.addEventListener("click", () => {
      if (alb.tracks.length === 0) return;
      const list = shuffleArray(alb.tracks);
      upNextQueue = list.slice(1);
      void playTrack(list[0], { resetQueue: false });
    });

    actions.appendChild(playBtnEl);
    actions.appendChild(shufBtnEl);
    meta.appendChild(title);
    meta.appendChild(sub);
    meta.appendChild(actions);
    hero.appendChild(img);
    hero.appendChild(meta);
    mainViewEl.appendChild(hero);

    const list = document.createElement("div");
    list.className = "track-list";
    alb.tracks.forEach((t, idx) => {
      list.appendChild(
        createTrackRow(t, () => {
          upNextQueue = alb.tracks.slice(idx + 1);
          void playTrack(t, { resetQueue: false });
        })
      );
    });
    mainViewEl.appendChild(list);
    return;
  }

  if (activeView === "upnext") {
    listHeading.textContent = `Up Next (${upNextQueue.length})`;
    if (upNextQueue.length === 0) {
      renderEmpty("≡", "Up Next is empty", "Play any song to populate Radio tracks automatically.");
      return;
    }
    const list = document.createElement("div");
    list.className = "track-list";
    upNextQueue.forEach((t, idx) => {
      list.appendChild(
        createTrackRow(t, () => {
          upNextQueue = upNextQueue.slice(idx + 1);
          void playTrack(t, { resetQueue: false });
        })
      );
    });
    mainViewEl.appendChild(list);
    return;
  }

  if (activeView === "playlists") {
    listHeading.textContent = `Playlists (${playlists.length})`;
    if (playlists.length === 0) {
      renderEmpty(
        "♫",
        "No playlists yet",
        "Type a name above to create your first playlist, or press Add on the player bar."
      );
      return;
    }

    for (const pl of playlists) {
      const card = document.createElement("div");
      card.className = "playlist-card";
      card.addEventListener("click", () => {
        activePlaylistId = pl.id;
        navigateTo("playlist");
      });

      const coverThumb = pl.tracks[0]?.thumbnail;
      if (coverThumb) {
        const img = document.createElement("img");
        img.className = "playlist-cover";
        img.src = coverThumb;
        img.alt = "";
        img.loading = "lazy";
        img.decoding = "async";
        card.appendChild(img);
      } else {
        const placeholder = document.createElement("div");
        placeholder.className = "playlist-cover";
        placeholder.textContent = "♫";
        card.appendChild(placeholder);
      }

      const meta = document.createElement("div");
      meta.className = "playlist-card-meta";
      const title = document.createElement("div");
      title.className = "playlist-card-title";
      title.textContent = pl.name;
      const sub = document.createElement("div");
      sub.className = "playlist-card-sub";
      sub.textContent = `${pl.tracks.length} song${pl.tracks.length === 1 ? "" : "s"}`;
      meta.appendChild(title);
      meta.appendChild(sub);

      const actions = document.createElement("div");
      actions.className = "playlist-card-actions";

      const playAll = document.createElement("button");
      playAll.type = "button";
      playAll.className = "pill-btn active";
      playAll.textContent = "Play";
      playAll.addEventListener("click", (e) => {
        e.stopPropagation();
        if (pl.tracks.length === 0) {
          showToast("Playlist is empty");
          return;
        }
        const list = shuffleEnabled ? shuffleArray(pl.tracks) : pl.tracks;
        upNextQueue = list.slice(1);
        void playTrack(list[0], { resetQueue: false });
      });

      actions.appendChild(playAll);
      card.appendChild(meta);
      card.appendChild(actions);
      mainViewEl.appendChild(card);
    }
    return;
  }

  if (activeView === "playlist") {
    const pl = playlists.find((p) => p.id === activePlaylistId);
    if (!pl) {
      navigateTo("playlists", false);
      return;
    }

    listHeading.textContent = pl.name;

    const hero = document.createElement("div");
    hero.className = "hero-banner";
    const coverThumb = pl.tracks[0]?.thumbnail;
    if (coverThumb) {
      const img = document.createElement("img");
      img.className = "hero-img";
      img.src = coverThumb;
      img.alt = "";
      hero.appendChild(img);
    } else {
      const placeholder = document.createElement("div");
      placeholder.className = "hero-img";
      placeholder.textContent = "♫";
      hero.appendChild(placeholder);
    }

    const meta = document.createElement("div");
    meta.className = "hero-meta";
    const title = document.createElement("div");
    title.className = "hero-title";
    title.textContent = pl.name;
    const sub = document.createElement("div");
    sub.className = "hero-sub";
    sub.textContent = `Playlist • ${pl.tracks.length} song${pl.tracks.length === 1 ? "" : "s"}`;

    const actions = document.createElement("div");
    actions.className = "hero-actions";

    const playAll = document.createElement("button");
    playAll.type = "button";
    playAll.className = "pill-btn active";
    playAll.textContent = "Play All";
    playAll.addEventListener("click", () => {
      if (pl.tracks.length === 0) return;
      upNextQueue = pl.tracks.slice(1);
      void playTrack(pl.tracks[0], { resetQueue: false });
    });

    const shufBtnEl = document.createElement("button");
    shufBtnEl.type = "button";
    shufBtnEl.className = "pill-btn outline";
    shufBtnEl.textContent = "Shuffle";
    shufBtnEl.addEventListener("click", () => {
      if (pl.tracks.length === 0) return;
      const list = shuffleArray(pl.tracks);
      upNextQueue = list.slice(1);
      void playTrack(list[0], { resetQueue: false });
    });

    const delBtn = document.createElement("button");
    delBtn.type = "button";
    delBtn.className = "pill-btn danger";
    delBtn.textContent = "Delete Playlist";
    delBtn.addEventListener("click", async () => {
      if (!isTauriEnv()) {
        playlists = playlists.filter((p) => p.id !== pl.id);
        showToast(`Deleted "${pl.name}"`);
        navigateTo("playlists", false);
        return;
      }
      try {
        playlists = await invoke<SavedPlaylist[]>("delete_playlist", { playlistId: pl.id });
        showToast(`Deleted "${pl.name}"`);
        navigateTo("playlists", false);
      } catch (err) {
        showStatus(`Delete failed: ${String(err)}`, true);
      }
    });

    actions.appendChild(playAll);
    actions.appendChild(shufBtnEl);
    actions.appendChild(delBtn);
    meta.appendChild(title);
    meta.appendChild(sub);
    meta.appendChild(actions);
    hero.appendChild(meta);
    mainViewEl.appendChild(hero);

    if (pl.tracks.length === 0) {
      renderEmpty(
        "♪",
        "This playlist is empty",
        "Use the Add button on the player bar or ⋮ on any track to add songs here."
      );
      return;
    }

    const list = document.createElement("div");
    list.className = "track-list";
    pl.tracks.forEach((t, idx) => {
      list.appendChild(
        createTrackRow(
          t,
          () => {
            upNextQueue = pl.tracks.slice(idx + 1);
            void playTrack(t, { resetQueue: false });
          },
          async () => {
            if (!isTauriEnv()) {
              pl.tracks = pl.tracks.filter((x) => x.id !== t.id);
              showToast("Removed from playlist");
              renderView();
              return;
            }
            try {
              playlists = await invoke<SavedPlaylist[]>("remove_track_from_playlist", {
                playlistId: pl.id,
                trackId: t.id,
              });
              showToast("Removed from playlist");
              renderView();
            } catch (err) {
              showStatus(`Remove failed: ${String(err)}`, true);
            }
          }
        )
      );
    });
    mainViewEl.appendChild(list);
  }
}

/* ================= Playback & Data Logic ================= */

async function playArtistRadio(artist: ArtistPage, doShuffle: boolean): Promise<void> {
  const pid = doShuffle
    ? artist.shufflePlaylistId || artist.radioPlaylistId
    : artist.radioPlaylistId || artist.shufflePlaylistId;

  if (pid && isTauriEnv()) {
    showStatus(`Starting ${artist.name} ${doShuffle ? "Shuffle" : "Mix"}...`);
    try {
      const radio = await invoke<RadioResponse>("get_radio_queue", {
        videoId: null,
        playlistId: pid,
        chipParams: null,
      });
      if (radio.tracks.length > 0) {
        radioChips = radio.chips;
        activeRadioChipParams = null;
        const tracks = doShuffle ? smartShuffleTracks(radio.tracks) : radio.tracks;
        upNextQueue = tracks.slice(1);
        hideStatus();
        await playTrack(tracks[0], { resetQueue: false });
        return;
      }
    } catch {
      // Fallback
    }
  }

  if (artist.topSongs.length > 0) {
    const tracks = doShuffle ? shuffleArray(artist.topSongs) : artist.topSongs;
    upNextQueue = tracks.slice(1);
    void playTrack(tracks[0], { resetQueue: false });
  }
}

async function refreshHomeFeed(): Promise<void> {
  if (!isTauriEnv()) return;
  try {
    homeFeed = await invoke<HomeFeed>("get_home_feed");
    if (activeView === "home") renderView();
  } catch {
    // Non-fatal
  }
}

async function refreshLiked(): Promise<void> {
  if (!isTauriEnv()) return;
  try {
    likedTracks = await invoke<Track[]>("list_liked_tracks");
    updateLikeButtonUi();
    if (activeView === "liked") renderView();
  } catch {
    // Non-fatal
  }
}

async function refreshPlaylists(): Promise<void> {
  if (!isTauriEnv()) return;
  try {
    playlists = await invoke<SavedPlaylist[]>("list_playlists");
    if (activeView === "playlists" || activeView === "playlist") renderView();
  } catch {
    // Non-fatal
  }
}

async function toggleLikeForTrack(track: Track): Promise<void> {
  if (!isTauriEnv()) {
    const exists = likedTracks.some((t) => t.id === track.id);
    likedTracks = exists
      ? likedTracks.filter((t) => t.id !== track.id)
      : [track, ...likedTracks];
    updateLikeButtonUi();
    showToast(exists ? "Removed from Liked Songs" : "Added to Liked Songs");
    if (activeView === "liked") renderView();
    return;
  }

  try {
    const res = await invoke<ToggleLikeResult>("toggle_like_track", { track });
    likedTracks = res.tracks;
    updateLikeButtonUi();
    showToast(res.liked ? "Added to Liked Songs" : "Removed from Liked Songs");
    if (activeView === "liked") renderView();
  } catch (err) {
    showStatus(`Like failed: ${String(err)}`, true);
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
    const results = await invoke<SearchResponse>("search_music", { query: trimmed });
    searchData = results;
    navigateTo("results");
    if (!results.topArtist && results.songs.length === 0) {
      showStatus("No songs or artists found. Try another query.");
    } else {
      hideStatus();
    }
  } catch (err) {
    showStatus(`Search failed: ${String(err)}`, true);
  }
}

function rememberPlayedId(id: string): void {
  if (!recentPlayedIds.includes(id)) {
    recentPlayedIds.push(id);
    if (recentPlayedIds.length > 80) recentPlayedIds.shift();
  }
}

function updateNowPlayingArtistBtn(artistName: string, artistId?: string): void {
  npArtistBtn.textContent = artistName;
  npArtistBtn.classList.toggle("clickable", Boolean(artistId));
  npArtistBtn.onclick = artistId ? () => void openArtistPage(artistId) : null;
}

async function playTrack(track: Track, options: PlayOptions = {}): Promise<void> {
  if (!isTauriEnv()) {
    showStatus("UI Preview Mode: Audio streaming runs inside the Tauri app.");
    return;
  }

  const { resetQueue = false, fromAutoplay = false } = options;

  if (resetQueue) {
    upNextQueue = [];
    radioChips = [];
    activeRadioChipParams = null;
    radioSeedVideoId = track.id;
  }
  if (!fromAutoplay) consecutiveErrors = 0;

  if (currentTrack && currentTrack.id !== track.id) {
    playedHistory.push(currentTrack);
    if (playedHistory.length > 50) playedHistory.shift();
  }
  rememberPlayedId(track.id);

  const reqSeq = ++playRequestSeq;

  // Cleanly reset WebView media pipeline before switching tracks so it never gets stuck
  audioEl.pause();
  audioEl.removeAttribute("src");
  audioEl.load();

  currentTrack = track;
  currentAudioLoaded = false;
  npTitle.textContent = track.title;
  updateNowPlayingArtistBtn(`Starting (${quality === "low" ? "Low" : "128k"})...`);
  if (track.thumbnail) {
    npThumb.src = track.thumbnail;
    npThumb.classList.remove("hidden");
  }
  updateLikeButtonUi();
  updateSeekFill(0, 1);
  if (activeView === "upnext") renderView();
  else syncPlayingRowHighlight();

  try {
    const payload = await invoke<PlaybackPayload>("get_audio_stream", {
      videoId: track.id,
      quality,
    });

    if (reqSeq !== playRequestSeq) return;

    consecutiveErrors = 0;
    const { selection, playbackUrl, cached } = payload;
    if (!selection.track.artistId && track.artistId) {
      selection.track.artistId = track.artistId;
    }
    currentTrack = selection.track;
    currentAudioLoaded = true;
    saveLastTrack(selection.track);

    npTitle.textContent = selection.track.title;
    updateNowPlayingArtistBtn(selection.track.artist, selection.track.artistId);
    if (selection.track.thumbnail) {
      npThumb.src = selection.track.thumbnail;
      npThumb.classList.remove("hidden");
    }
    updateLikeButtonUi();

    const codecLabel = selection.stream.codec
      ? selection.stream.codec.toUpperCase()
      : "AUDIO";
    streamBadge.textContent = cached
      ? `CACHED · ${codecLabel} ${selection.stream.qualityLabel}`
      : `STREAMING → CACHE · ${codecLabel} ${selection.stream.qualityLabel}`;
    streamBadge.classList.toggle("cached", cached);

    const sep = playbackUrl.includes("?") ? "&" : "?";
    if (selection.track.durationSecs > 0) {
      seekBar.max = String(selection.track.durationSecs);
      seekBar.value = "0";
      updateSeekFill(0, selection.track.durationSecs);
    }
    audioEl.src = `${playbackUrl}${sep}r=${reqSeq}`;
    audioEl.load();
    if (isAudioFxActive(audioFx)) {
      applyAudioFx(false, true);
    }
    await audioEl.play();
    resumeAudioCtxIfNeeded();
    recoveredTrackId = null;
    setPlayIcon(true);
    hideStatus();
    if (activeView === "upnext") renderView();
    else syncPlayingRowHighlight();

    void populateUpNextAndPrefetch(selection.track.id);
  } catch (err) {
    if (reqSeq !== playRequestSeq) return;
    updateNowPlayingArtistBtn("Playback failed");
    setPlayIcon(false);
    showStatus(`Stream error: ${String(err)}`, true);

    if (fromAutoplay && consecutiveErrors < 3 && upNextQueue.length > 0) {
      consecutiveErrors += 1;
      showToast("Skipped unavailable track");
      void playNext(true);
    }
  }
}

async function populateUpNextAndPrefetch(videoId: string): Promise<void> {
  if (upNextQueue.length < 6) {
    try {
      const radio = await invoke<RadioResponse>("get_radio_queue", {
        videoId,
        playlistId: null,
        chipParams: activeRadioChipParams,
      });

      if (radio.chips.length > 0) {
        radioChips = radio.chips;
        radioSeedVideoId = videoId;
      }

      let tracksToUse = radio.tracks;
      if (!activeRadioChipParams && upNextQueue.length === 0) {
        const popularChip = radio.chips.find((c) => c.label.toLowerCase() === "popular");
        if (popularChip) {
          try {
            const popRadio = await invoke<RadioResponse>("get_radio_queue", {
              videoId,
              playlistId: null,
              chipParams: popularChip.params,
            });
            if (popRadio.tracks.length > 0) {
              tracksToUse = popRadio.tracks;
              activeRadioChipParams = popularChip.params;
            }
          } catch {
            // Keep default
          }
        }
      }

      const seen = new Set<string>(recentPlayedIds);
      seen.add(videoId);
      for (const existing of upNextQueue) seen.add(existing.id);

      let additions = tracksToUse.filter((t) => !seen.has(t.id));
      if (shuffleEnabled) additions = smartShuffleTracks(additions);
      upNextQueue = upNextQueue.concat(additions);
      if (activeView === "upnext") renderView();
    } catch {
      // Non-fatal
    }
  }

  const nextTrack = upNextQueue[0];
  if (nextTrack) {
    try {
      await invoke<boolean>("prefetch_track", { videoId: nextTrack.id, quality });
    } catch {
      // Non-fatal
    }
  }
}

function togglePlay(): void {
  resumeAudioCtxIfNeeded();
  if (!currentAudioLoaded && currentTrack) {
    // Resume last session track on first Play click!
    void playTrack(currentTrack, { resetQueue: upNextQueue.length === 0 });
    return;
  }
  if (!audioEl.src) return;
  if (audioEl.paused) void audioEl.play();
  else audioEl.pause();
}

async function playNext(fromEnded = false): Promise<void> {
  if (fromEnded && repeatMode === "one" && currentTrack) {
    audioEl.currentTime = 0;
    void audioEl.play();
    return;
  }

  let next = upNextQueue.shift();

  if (!next && currentTrack && isTauriEnv()) {
    try {
      const radio = await invoke<RadioResponse>("get_radio_queue", {
        videoId: currentTrack.id,
        playlistId: null,
        chipParams: activeRadioChipParams,
      });
      const seen = new Set<string>(recentPlayedIds);
      seen.add(currentTrack.id);
      const fresh = radio.tracks.filter((t) => !seen.has(t.id));
      const pool = fresh.length > 0 ? fresh : radio.tracks.filter((t) => t.id !== currentTrack?.id);
      if (pool.length > 0) {
        const ordered = shuffleEnabled ? smartShuffleTracks(pool) : pool;
        next = ordered[0];
        upNextQueue = ordered.slice(1);
      }
    } catch {
      // Non-fatal
    }
  }

  if (next) {
    if (repeatMode === "all" && currentTrack) upNextQueue.push(currentTrack);
    await playTrack(next, { resetQueue: false, fromAutoplay: fromEnded });
    return;
  }

  if (repeatMode === "all" && playedHistory.length > 0) {
    const first = playedHistory.shift();
    if (first) await playTrack(first, { resetQueue: false, fromAutoplay: fromEnded });
  }
}

function playPrev(): void {
  if (audioEl.currentTime > 3) {
    audioEl.currentTime = 0;
    return;
  }
  const prev = playedHistory.pop();
  if (prev) void playTrack(prev, { resetQueue: false });
}

function adjustVolume(delta: number): void {
  applySliderVolume(sliderVolume + delta);
}

function setBitrate(nextQuality: BitrateQuality): void {
  quality = nextQuality;
  bitrateLowBtn.classList.toggle("active", quality === "low");
  bitrateNormalBtn.classList.toggle("active", quality === "normal");
}

function hideSuggestions(): void {
  suggestions = [];
  activeSuggestionIdx = -1;
  suggestionsListEl.innerHTML = "";
  suggestionsListEl.classList.add("hidden");
}

function renderSuggestions(): void {
  suggestionsListEl.innerHTML = "";
  if (suggestions.length === 0) {
    suggestionsListEl.classList.add("hidden");
    return;
  }

  suggestions.forEach((text, idx) => {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "suggestion-item";
    if (idx === activeSuggestionIdx) btn.classList.add("active");
    btn.innerHTML =
      '<svg class="suggestion-icon" viewBox="0 0 24 24" width="16" height="16" fill="currentColor" aria-hidden="true"><path d="M15.5 14h-.79l-.28-.27A6.47 6.47 0 0 0 16 9.5 6.5 6.5 0 1 0 9.5 16c1.61 0 3.09-.59 4.23-1.57l.27.28v.79l5 4.99L20.49 19l-4.99-5zm-6 0C7.01 14 5 11.99 5 9.5S7.01 5 9.5 5 14 7.01 14 9.5 11.99 14 9.5 14z"/></svg>';
    const span = document.createElement("span");
    span.textContent = text;
    btn.appendChild(span);

    btn.addEventListener("pointerdown", (e) => {
      e.preventDefault();
      searchInput.value = text;
      searchInput.blur();
      hideSuggestions();
      void handleSearch(text);
    });

    suggestionsListEl.appendChild(btn);
  });

  suggestionsListEl.classList.remove("hidden");
}

async function fetchSuggestions(input: string): Promise<void> {
  const trimmed = input.trim();
  if (!trimmed || !isTauriEnv()) {
    hideSuggestions();
    return;
  }

  const seq = ++suggestSeq;
  try {
    const items = await invoke<string[]>("get_search_suggestions", { input: trimmed });
    if (seq !== suggestSeq || document.activeElement !== searchInput) return;
    suggestions = items;
    activeSuggestionIdx = -1;
    renderSuggestions();
  } catch {
    hideSuggestions();
  }
}

function goHome(): void {
  hideSuggestions();
  viewHistory.length = 0;
  navigateTo("home", false);
  void refreshHomeFeed();
}

/* ================= Event Listeners ================= */

brandBtn.addEventListener("click", goHome);
navHomeBtn.addEventListener("click", goHome);
navLikedBtn.addEventListener("click", () => {
  navigateTo("liked");
  void refreshLiked();
});
navUpNextBtn.addEventListener("click", () => navigateTo("upnext"));
navPlaylistsBtn.addEventListener("click", () => {
  navigateTo("playlists");
  void refreshPlaylists();
});
navResultsBtn.addEventListener("click", () => navigateTo("results"));

searchInput.addEventListener("input", () => {
  if (suggestTimer !== null) window.clearTimeout(suggestTimer);
  const val = searchInput.value;
  if (!val.trim()) {
    hideSuggestions();
    return;
  }
  suggestTimer = window.setTimeout(() => void fetchSuggestions(val), 120);
});

searchInput.addEventListener("keydown", (e) => {
  if (suggestions.length === 0) return;

  if (e.key === "ArrowDown") {
    e.preventDefault();
    activeSuggestionIdx = (activeSuggestionIdx + 1) % suggestions.length;
    searchInput.value = suggestions[activeSuggestionIdx];
    renderSuggestions();
  } else if (e.key === "ArrowUp") {
    e.preventDefault();
    activeSuggestionIdx =
      activeSuggestionIdx <= 0 ? suggestions.length - 1 : activeSuggestionIdx - 1;
    searchInput.value = suggestions[activeSuggestionIdx];
    renderSuggestions();
  } else if (e.key === "Escape") {
    hideSuggestions();
  }
});

searchInput.addEventListener("blur", () => window.setTimeout(hideSuggestions, 120));

searchForm.addEventListener("submit", (e) => {
  e.preventDefault();
  searchInput.blur();
  hideSuggestions();
  void handleSearch(searchInput.value);
});

playlistCreateBar.addEventListener("submit", (e) => {
  e.preventDefault();
  const name = playlistNameInput.value;
  playlistNameInput.value = "";
  void handleCreatePlaylist(name, null);
});

likedPlayAllBtn.addEventListener("click", () => {
  if (likedTracks.length === 0) return;
  upNextQueue = likedTracks.slice(1);
  void playTrack(likedTracks[0], { resetQueue: false });
});

likedShuffleAllBtn.addEventListener("click", () => {
  if (likedTracks.length === 0) return;
  const list = shuffleArray(likedTracks);
  upNextQueue = list.slice(1);
  void playTrack(list[0], { resetQueue: false });
});

bitrateLowBtn.addEventListener("click", () => setBitrate("low"));
bitrateNormalBtn.addEventListener("click", () => setBitrate("normal"));

shuffleBtn.addEventListener("click", () => {
  shuffleEnabled = !shuffleEnabled;
  shuffleBtn.classList.toggle("active", shuffleEnabled);
  if (shuffleEnabled && upNextQueue.length > 1) {
    upNextQueue = smartShuffleTracks(upNextQueue);
    if (activeView === "upnext") renderView();
  }
});

repeatBtn.addEventListener("click", () => {
  repeatMode = repeatMode === "off" ? "all" : repeatMode === "all" ? "one" : "off";
  updateRepeatUi();
});

playBtn.addEventListener("click", togglePlay);
prevBtn.addEventListener("click", playPrev);
nextBtn.addEventListener("click", () => void playNext(false));

likeBtn.addEventListener("click", () => {
  if (currentTrack) void toggleLikeForTrack(currentTrack);
});

addPlaylistBtn.addEventListener("click", () => {
  if (!currentTrack) {
    showToast("Play a song first to add it to a playlist");
    return;
  }
  void openPlaylistModal(currentTrack);
});

muteBtn.addEventListener("click", () => {
  if (audioEl.muted || sliderVolume === 0) {
    applySliderVolume(lastNonZeroSlider > 0 ? lastNonZeroSlider : 0.45);
  } else {
    lastNonZeroSlider = sliderVolume;
    applySliderVolume(0, false);
  }
});

volumeBar.addEventListener("input", () => applySliderVolume(Number(volumeBar.value)));

moreBtn.addEventListener("click", (e) => {
  e.stopPropagation();
  closeTrackMenu();
  morePopover.classList.toggle("hidden");
});

// Close context menus immediately on any outside tap/click (works reliably on Android touch & Desktop)
document.addEventListener("pointerdown", (e) => {
  const target = e.target as Node | null;
  if (!trackMenu.classList.contains("hidden")) {
    const insideMenu = target ? trackMenu.contains(target) : false;
    const onAnchor = target && trackMenuAnchor ? trackMenuAnchor.contains(target) : false;
    if (!insideMenu && !onAnchor) {
      closeTrackMenu();
    }
  }
  if (!morePopover.classList.contains("hidden")) {
    const insideMore = target ? morePopover.contains(target) : false;
    const onMoreBtn = target ? moreBtn.contains(target) : false;
    if (!insideMore && !onMoreBtn) {
      morePopover.classList.add("hidden");
    }
  }
});

// Close floating menus immediately when scrolling or rotating screen so they never float over content
contentEl.addEventListener(
  "scroll",
  () => {
    if (!trackMenu.classList.contains("hidden")) closeTrackMenu();
    if (!morePopover.classList.contains("hidden")) morePopover.classList.add("hidden");
  },
  { passive: true }
);

window.addEventListener(
  "resize",
  () => {
    if (!trackMenu.classList.contains("hidden")) closeTrackMenu();
    if (!morePopover.classList.contains("hidden")) morePopover.classList.add("hidden");
  },
  { passive: true }
);

popoverLikedBtn.addEventListener("click", () => {
  morePopover.classList.add("hidden");
  navigateTo("liked");
  void refreshLiked();
});

popoverSettingsBtn.addEventListener("click", () => {
  morePopover.classList.add("hidden");
  void openSettingsModal();
});

audioEl.addEventListener("play", () => {
  setPlayIcon(true);
  if (isAudioFxActive(audioFx)) {
    applyAudioFx(false, true);
  } else {
    resumeAudioCtxIfNeeded();
  }
});
audioEl.addEventListener("pause", () => setPlayIcon(false));
audioEl.addEventListener("ended", () => void playNext(true));
audioEl.addEventListener("error", () => {
  if (!currentAudioLoaded || !currentTrack || !isTauriEnv()) return;
  const failedTrack = currentTrack;
  if (recoveredTrackId === failedTrack.id) return;
  recoveredTrackId = failedTrack.id;
  showToast("Stream stalled — retrying automatically...");
  void invoke("invalidate_cached_track", { videoId: failedTrack.id, quality })
    .catch(() => {})
    .finally(() => {
      if (currentTrack && currentTrack.id === failedTrack.id) {
        void playTrack(failedTrack, { resetQueue: false });
      }
    });
});

function getActiveDuration(): number {
  if (Number.isFinite(audioEl.duration) && audioEl.duration > 0) {
    return audioEl.duration;
  }
  return currentTrack?.durationSecs || 0;
}

function showSeekTooltip(secs: number, ratio: number): void {
  const clampedRatio = Math.min(1, Math.max(0, ratio));
  const barWidth = progressWrap.clientWidth || window.innerWidth;
  const halfPill = Math.max(24, (seekTooltip.offsetWidth || 50) / 2);
  const rawX = clampedRatio * barWidth;
  const clampedX = Math.max(halfPill + 6, Math.min(barWidth - halfPill - 6, rawX));
  seekTooltip.textContent = formatTime(secs);
  seekTooltip.style.left = `${clampedX}px`;
  seekTooltip.classList.remove("hidden");
}

function hideSeekTooltip(): void {
  seekTooltip.classList.add("hidden");
  seekBar.classList.remove("is-seeking");
}

audioEl.addEventListener("timeupdate", () => {
  if (isSeeking) return;
  const duration = getActiveDuration();
  if (duration > 0) {
    seekBar.max = String(duration);
    seekBar.value = String(audioEl.currentTime);
    updateSeekFill(audioEl.currentTime, duration);
  }
  timeDisplay.textContent = `${formatTime(audioEl.currentTime)} / ${formatTime(duration)}`;
});

// Desktop hover preview tooltip along seek bar (YouTube Music style)
progressWrap.addEventListener("pointermove", (e) => {
  if (e.pointerType !== "mouse" || isSeeking) return;
  const dur = getActiveDuration();
  if (dur <= 0) return;
  const rect = progressWrap.getBoundingClientRect();
  if (rect.width <= 0) return;
  const ratio = Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width));
  showSeekTooltip(ratio * dur, ratio);
});

progressWrap.addEventListener("pointerleave", () => {
  if (!isSeeking) hideSeekTooltip();
});

seekBar.addEventListener("pointerdown", (e) => {
  const dur = getActiveDuration();
  if (dur <= 0) return;
  isSeeking = true;
  seekBar.classList.add("is-seeking");
  const rect = progressWrap.getBoundingClientRect();
  if (rect.width > 0) {
    const ratio = Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width));
    showSeekTooltip(ratio * dur, ratio);
  }
});

seekBar.addEventListener("input", () => {
  const dur = getActiveDuration();
  isSeeking = true;
  seekBar.classList.add("is-seeking");
  const val = Number(seekBar.value);
  const max = Number(seekBar.max) || dur || 1;
  updateSeekFill(val, max);
  if (dur > 0) {
    timeDisplay.textContent = `${formatTime(val)} / ${formatTime(max)}`;
    showSeekTooltip(val, val / max);
  }
});

function commitSeekAndHide(): void {
  if (!isSeeking) return;
  if (currentAudioLoaded && Number.isFinite(audioEl.duration) && audioEl.duration > 0) {
    audioEl.currentTime = Number(seekBar.value);
  }
  isSeeking = false;
  hideSeekTooltip();
}

seekBar.addEventListener("change", commitSeekAndHide);
seekBar.addEventListener("touchend", commitSeekAndHide, { passive: true });
seekBar.addEventListener("touchcancel", commitSeekAndHide, { passive: true });
window.addEventListener("pointerup", commitSeekAndHide);
window.addEventListener("pointercancel", commitSeekAndHide);

/* ================= In-App Keyboard Shortcuts (Focused Window Only) ================= */
window.addEventListener("keydown", (e) => {
  const target = e.target as HTMLElement | null;
  const tag = target?.tagName || "";
  const isTyping = tag === "INPUT" || tag === "TEXTAREA" || target?.isContentEditable;

  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
    e.preventDefault();
    searchInput.focus();
    searchInput.select();
    return;
  }

  if (isTyping) return;

  if (e.key === "/") {
    e.preventDefault();
    searchInput.focus();
  } else if (e.code === "Space" && tag !== "BUTTON") {
    e.preventDefault();
    togglePlay();
  } else if (e.key === "ArrowRight" && currentAudioLoaded && audioEl.duration) {
    e.preventDefault();
    audioEl.currentTime = Math.min(audioEl.duration, audioEl.currentTime + 5);
  } else if (e.key === "ArrowLeft" && currentAudioLoaded) {
    e.preventDefault();
    audioEl.currentTime = Math.max(0, audioEl.currentTime - 5);
  } else if (e.key.toLowerCase() === "m") {
    muteBtn.click();
  } else if (e.key === "Escape") {
    closeTrackMenu();
    closePlaylistModal();
    closeSettingsModal();
  }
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

settingsBtn.addEventListener("click", () => void openSettingsModal());
modalClose.addEventListener("click", closeSettingsModal);
modalCancel.addEventListener("click", closeSettingsModal);
settingsModal.addEventListener("click", (e) => {
  if (e.target === settingsModal) closeSettingsModal();
});

/* ================= Sound Enhancement & Lite UI Controls ================= */

soundPresetsEl.querySelectorAll<HTMLButtonElement>(".preset-btn").forEach((btn) => {
  btn.addEventListener("click", () => {
    const key = btn.dataset.preset as Exclude<SoundPreset, "custom"> | undefined;
    if (!key || !(key in SOUND_PRESETS)) return;
    const preset = SOUND_PRESETS[key];
    audioFx = {
      preset: key,
      antiClip: preset.antiClip,
      bass: preset.bass,
      mid: preset.mid,
      treble: preset.treble,
    };
    applyAudioFx(true, true);
  });
});

toggleAntiClipBtn.addEventListener("click", () => {
  audioFx.antiClip = !audioFx.antiClip;
  if (
    !audioFx.antiClip &&
    audioFx.bass === 0 &&
    audioFx.mid === 0 &&
    audioFx.treble === 0
  ) {
    audioFx.preset = "off";
  } else if (audioFx.preset === "off") {
    audioFx.preset = "custom";
  }
  applyAudioFx(true, true);
});

function handleEqSliderInput(): void {
  audioFx.bass = clampEqDb(eqBassSlider.value);
  audioFx.mid = clampEqDb(eqMidSlider.value);
  audioFx.treble = clampEqDb(eqTrebleSlider.value);
  if (
    !audioFx.antiClip &&
    audioFx.bass === 0 &&
    audioFx.mid === 0 &&
    audioFx.treble === 0
  ) {
    audioFx.preset = "off";
  } else {
    audioFx.preset = "custom";
  }
  applyAudioFx(true, true);
}

eqBassSlider.addEventListener("input", handleEqSliderInput);
eqMidSlider.addEventListener("input", handleEqSliderInput);
eqTrebleSlider.addEventListener("input", handleEqSliderInput);

soundResetBtn.addEventListener("click", () => {
  audioFx = { preset: "off", antiClip: false, bass: 0, mid: 0, treble: 0 };
  applyAudioFx(true, false);
  showToast("Sound reset to Original");
});

toggleLiteUiBtn.addEventListener("click", () => {
  applyLiteUi(!liteUiEnabled, true);
  showToast(liteUiEnabled ? "Lite UI Mode enabled" : "Lite UI Mode disabled");
});

advToggleBtn.addEventListener("click", () => {
  const isNowHidden = advContent.classList.toggle("hidden");
  advToggleBtn.setAttribute("aria-expanded", String(!isNowHidden));
  advChevron.textContent = isNowHidden ? "▾" : "▴";
});

clearCacheBtn.addEventListener("click", async () => {
  if (!isTauriEnv()) return;
  try {
    const stats = await invoke<CacheStats>("clear_cache");
    cacheStatsText.textContent = `${formatMb(stats.totalBytes)} / ${formatMb(stats.maxBytes)} (${stats.fileCount} tracks)`;
    showToast("Rolling cache cleared");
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
    showToast(`Saved ${lines.length} Piped instance(s)`);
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
        void playNext(false);
        break;
      case "prev":
        playPrev();
        break;
      case "vol-up":
        adjustVolume(0.06);
        break;
      case "vol-down":
        adjustVolume(-0.06);
        break;
    }
  });
  void refreshHomeFeed();
  void refreshLiked();
  void refreshPlaylists();
  void runUpdateCheck(false);
  if (ANDROID_MODE) {
    // Android Hardware/Gesture Back Button:
    // Close popups/menus -> Back from detail view -> Go to Home -> Exit when already on Home
    void onBackButtonPress(() => {
      if (!suggestionsListEl.classList.contains("hidden")) {
        hideSuggestions();
        searchInput.blur();
        return;
      }
      if (!trackMenu.classList.contains("hidden")) {
        closeTrackMenu();
        return;
      }
      if (!morePopover.classList.contains("hidden")) {
        morePopover.classList.add("hidden");
        return;
      }
      if (!playlistModal.classList.contains("hidden")) {
        closePlaylistModal();
        return;
      }
      if (!settingsModal.classList.contains("hidden")) {
        closeSettingsModal();
        return;
      }
      if (!updateModal.classList.contains("hidden")) {
        if (!updateModalLater.disabled) updateModalLater.click();
        return;
      }
      if (activeView === "artist" || activeView === "album" || activeView === "playlist") {
        navigateBack();
        return;
      }
      if (activeView !== "home") {
        goHome();
        return;
      }
      void exitApp(0);
    }).catch(() => {});
  } else {
    // Desktop: check every 5 minutes + when returning from tray (throttled to >= 2 min)
    window.setInterval(() => void runUpdateCheck(false), 5 * 60 * 1000);
    window.addEventListener("focus", () => void runUpdateCheck(false));
  }
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) {
      if (!audioEl.paused) resumeAudioCtxIfNeeded();
      if (!ANDROID_MODE) void runUpdateCheck(false);
    }
  });
} else {
  showStatus("UI Preview Mode (Browser): Run the GitHub Actions Windows build to stream audio.");
}

applyLiteUi(liteUiEnabled, false);
applyAudioFx(false, false);
applySliderVolume(sliderVolume, false);
restoreLastTrack();
updateRepeatUi();
updateLikeButtonUi();
renderView();
