// Runs in every page before its own scripts. Implements the Lively API on top of web messages
// and freezes the page while it is paused.
(() => {
    "use strict";
    const PREFIX = "lu-wallpaper:";
    let frozen = false;

    // ---- Freeze: requestAnimationFrame callbacks wait until the page continues ----------------
    const request = window.requestAnimationFrame.bind(window);
    const cancel = window.cancelAnimationFrame.bind(window);
    const waiting = new Map();
    let nextId = 0x40000000;
    // Time does not pass while frozen, otherwise animations would jump.
    let lost = 0;
    let frozenAt = 0;
    window.requestAnimationFrame = (callback) => {
        if (frozen) {
            waiting.set(++nextId, callback);
            return nextId;
        }
        return request((time) => callback(time - lost));
    };
    window.cancelAnimationFrame = (id) => {
        if (!waiting.delete(id)) cancel(id);
    };

    let pausedMedia = [];
    let pausedAnimations = [];

    function freeze() {
        if (frozen) return;
        frozen = true;
        frozenAt = performance.now();
        pausedMedia = [...document.querySelectorAll("video, audio")].filter((m) => !m.paused);
        pausedMedia.forEach((m) => m.pause());
        pausedAnimations = document.getAnimations().filter((a) => a.playState === "running");
        pausedAnimations.forEach((a) => a.pause());
    }

    function resume() {
        if (!frozen) return;
        frozen = false;
        lost += performance.now() - frozenAt;
        pausedMedia.forEach((m) => m.play().catch(() => {}));
        pausedAnimations.forEach((a) => {
            try {
                a.play();
            } catch {}
        });
        pausedMedia = pausedAnimations = [];
        const callbacks = [...waiting.values()];
        waiting.clear();
        callbacks.forEach((c) => window.requestAnimationFrame(c));
    }

    // ---- Volume: WebView2 can only mute, so the volume is applied to the media elements --------
    let volume = 1;
    const ownVolume = new WeakMap();

    function applyVolume(media) {
        if (!ownVolume.has(media)) ownVolume.set(media, media.volume);
        media.volume = ownVolume.get(media) * volume;
    }
    document.addEventListener("play", (e) => applyVolume(e.target), true);

    const everywhere = {
        freeze: (value) => (value ? freeze() : resume()),
        volume: (value) => {
            volume = value;
            document.querySelectorAll("video, audio").forEach(applyVolume);
        },
    };

    // Frames do not receive messages of the host.
    function spread(kind, value) {
        everywhere[kind](value);
        for (let i = 0; i < window.frames.length; i++) {
            window.frames[i].postMessage(PREFIX + JSON.stringify([kind, value]), "*");
        }
    }

    if (window !== window.top) {
        window.addEventListener("message", (e) => {
            if (e.source === window.parent && typeof e.data === "string" && e.data.startsWith(PREFIX)) {
                e.stopImmediatePropagation();
                const [kind, value] = JSON.parse(e.data.slice(PREFIX.length));
                if (Object.hasOwn(everywhere, kind)) spread(kind, value);
            }
        });
        return;
    }

    // ---- Lively API ----------------------------------------------------------------------------
    // The bare names also find functions declared with const or let.
    /* global livelyPropertyListener, livelyAudioListener, livelySystemInformation,
              livelyCurrentTrack, livelyWallpaperPlaybackChanged */
    const handlers = {
        property: ([name, value]) =>
            typeof livelyPropertyListener === "function" && livelyPropertyListener(name, value),
        audio: (data) => typeof livelyAudioListener === "function" && livelyAudioListener(data),
        system: (json) =>
            typeof livelySystemInformation === "function" && livelySystemInformation(json),
        track: (json) => typeof livelyCurrentTrack === "function" && livelyCurrentTrack(json),
        playback: (json) =>
            typeof livelyWallpaperPlaybackChanged === "function" &&
            livelyWallpaperPlaybackChanged(json),
        freeze: (value) => spread("freeze", value),
        volume: (value) => spread("volume", value),
    };
    window.chrome?.webview?.addEventListener("message", (e) => {
        const [kind, data] = e.data;
        handlers[kind]?.(data);
    });

    if (location.hostname === "www.shadertoy.com") {
        window.addEventListener("load", () => {
            for (const id of ["#shaderInfo", "#playerBar"]) {
                document.querySelector(id)?.style.setProperty("display", "none");
            }
            const canvas = document.querySelector("canvas");
            if (canvas) {
                canvas.style.cursor = "auto";
                canvas.ondblclick = null;
            }
        });
    }
})();
