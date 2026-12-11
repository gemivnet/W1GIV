// A clock for a hidden tab: a browser slows a page's own timers there, but not a worker's (web/src/components/digital/useWsjtx.ts).
setInterval(() => postMessage(0), 1000);
