import init, { parse_timetable } from "./laiturinaytto.js";

self.onmessage = async ({ data: url }) => {
  try {
    await init();
    const response = await fetch(url, { signal: AbortSignal.timeout(90_000) });
    if (!response.ok) throw new Error(`HSL returned HTTP ${response.status}`);
    const bytes = new Uint8Array(await response.arrayBuffer());
    self.postMessage(parse_timetable(bytes));
  } catch (error) {
    self.postMessage(new Error(String(error)));
  } finally {
    self.close();
  }
};
