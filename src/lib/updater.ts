import type { SubscriptionTier, UpdateCheck, UpdateChannel } from "../../shared/types";
import { api } from "./api";
import { APP_VERSION, checkForUpdate } from "./version";

export function channelFor(tier: SubscriptionTier): UpdateChannel {
  return tier === "pro" ? "pro" : "free";
}

export function channelLabel(channel: UpdateChannel): string {
  return channel === "pro" ? "Pro Priority" : "Free Standard";
}

/** Release notes arrive as Markdown; Settings only needs the readable lines. */
export function changelogLines(notes: string, limit = 5): string[] {
  return notes
    .split("\n")
    .map((line) => line.replace(/^[-*+#\s]+/, "").trim())
    .filter((line) => line.length > 0)
    .slice(0, limit);
}

/**
 * The engine owns the channel logic. When it is unreachable the browser falls
 * back to the public release feed so the banner still works in a plain tab.
 */
export async function checkUpdate(channel: UpdateChannel): Promise<UpdateCheck> {
  try {
    return await api.updateCheck(channel);
  } catch {
    const release = await checkForUpdate();
    return {
      current: APP_VERSION,
      channel,
      latest: release?.version ?? null,
      update_available: Boolean(release),
      release: release
        ? {
            version: release.version,
            tag: `v${release.version}`,
            notes: "",
            url: release.url,
            prerelease: false,
            published_at: null,
            assets: [],
          }
        : null,
      bundle: null,
      installed: null,
      silent: channel === "pro",
    };
  }
}

export async function applyUpdate(channel: UpdateChannel) {
  return api.updateApply(channel);
}
