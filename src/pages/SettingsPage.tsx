import {
  BadgeCheck,
  ChevronRight,
  Gauge,
  KeyRound,
  Layers,
  Moon,
  Play,
  Plus,
  Sun,
  Trash2,
  Zap,
} from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import type {
  AuthDevices,
  AuthUser,
  EngineStatus,
  ExecutionMode,
  ProviderKey,
  RoutingStrategy,
  SubscriptionStatus,
} from "../../shared/types";
import { AccountCard } from "../components/AccountCard";
import { MemoryVault } from "../components/MemoryVault";
import { PlanCard } from "../components/PlanCard";
import { UpdateCard } from "../components/UpdateCard";
import { api } from "../lib/api";
import { authCopy, resolveLanguage, uiCopy } from "../lib/locale";
import { focusPlanCard } from "../lib/subscription";
import { RINGTONES, previewRingtone } from "../lib/ringtones";
import type { Settings } from "../lib/settings";
import { APP_VERSION } from "../lib/version";

const EXECUTION: Array<{ id: ExecutionMode; label: string; hint: string }> = [
  {
    id: "manual",
    label: "Manual",
    hint: "Axo asks before any tool runs or any file is written.",
  },
  {
    id: "normal",
    label: "Normal",
    hint: "Read-only tools run on their own; writes still need your approval.",
  },
  {
    id: "auto",
    label: "Otomatis",
    hint: "Axo writes to the workspace without asking. Best for scratch projects.",
  },
];

const STRATEGIES: Array<{ id: RoutingStrategy; label: string }> = [
  { id: "balanced", label: "Balanced" },
  { id: "smartest", label: "Smartest" },
  { id: "fastest", label: "Fastest" },
  { id: "reliable", label: "Reliable" },
];

const PLATFORMS = [
  { id: "openrouter", label: "OpenRouter" },
  { id: "groq", label: "Groq" },
  { id: "cerebras", label: "Cerebras" },
  { id: "gemini", label: "Google AI Studio" },
  { id: "mistral", label: "Mistral" },
  { id: "together", label: "Together" },
  { id: "custom", label: "Custom OpenAI-compatible" },
];

export function SettingsPage({
  settings,
  onChange,
  onOpenAbout,
  subscription,
  onSubscriptionChange,
  focusPlan = false,
  onPlanFocused,
  planNotice,
  account,
  devices,
  onSignOut,
}: {
  settings: Settings;
  onChange: (patch: Partial<Settings>) => void;
  onOpenAbout: () => void;
  subscription: SubscriptionStatus | null;
  onSubscriptionChange: (status: SubscriptionStatus) => void;
  focusPlan?: boolean;
  onPlanFocused?: () => void;
  planNotice?: string | null;
  account: AuthUser | null;
  devices: AuthDevices | null;
  onSignOut: () => Promise<void>;
}) {
  const [status, setStatus] = useState<EngineStatus | null>(null);
  const [keys, setKeys] = useState<ProviderKey[]>([]);
  const [platform, setPlatform] = useState("openrouter");
  const [secret, setSecret] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const language = resolveLanguage(settings.language);
  const ui = uiCopy(language);

  const load = useCallback(async () => {
    try {
      const [engine, keyList] = await Promise.all([api.engineStatus(), api.keys()]);
      setStatus(engine);
      setKeys(keyList.keys);
      setError(null);
    } catch (caught) {
      setError((caught as Error).message);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    if (!focusPlan) return;
    focusPlanCard();
    onPlanFocused?.();
  }, [focusPlan, onPlanFocused]);

  const chooseEngine = async (engine: Settings["engine"]) => {
    onChange({ engine });
    try {
      await api.setEngine(engine, settings.strategy);
      await load();
    } catch (caught) {
      setError((caught as Error).message);
    }
  };

  const chooseStrategy = async (strategy: RoutingStrategy) => {
    onChange({ strategy });
    try {
      await api.setEngine(settings.engine, strategy);
      await load();
    } catch (caught) {
      setError((caught as Error).message);
    }
  };

  const addKey = async () => {
    if (!secret.trim()) return;
    setBusy(true);
    try {
      await api.addKey(platform, secret.trim());
      setSecret("");
      onChange({ engine: "full" });
      await api.setEngine("full", settings.strategy);
      await load();
    } catch (caught) {
      setError((caught as Error).message);
    } finally {
      setBusy(false);
    }
  };

  const quota = status?.usage;
  const used = quota?.tokens_used ?? 0;
  const budget = quota?.monthly_token_budget ?? 0;
  const percent = budget > 0 ? Math.min(100, (used / budget) * 100) : 0;

  return (
    <section className="axo-page axo-settings">
      <div className="axo-page-head">
        <div>
          <h1>Settings</h1>
          <p>Shape how Axo runs on this device.</p>
        </div>
      </div>

      <div className="axo-section">
        <p className="axo-kicker">{authCopy(language).account}</p>
        <AccountCard
          user={account}
          devices={devices}
          tier={subscription?.tier ?? "free"}
          language={language}
          onSignOut={onSignOut}
        />
      </div>

      <div className="axo-section">
        <p className="axo-kicker">Axo Pass</p>
        <PlanCard
          status={subscription}
          language={language}
          notice={planNotice}
          onActivated={onSubscriptionChange}
        />
      </div>

      <div className="axo-section">
        <p className="axo-kicker">Appearance</p>
        <div className="axo-card axo-settings-card">
          <div className="axo-segmented" role="radiogroup" aria-label="Theme">
            <button
              type="button"
              role="radio"
              aria-checked={settings.theme === "dark"}
              data-active={settings.theme === "dark"}
              onClick={() => onChange({ theme: "dark" })}
            >
              <Moon size={15} strokeWidth={1.6} />
              Dark
            </button>
            <button
              type="button"
              role="radio"
              aria-checked={settings.theme === "light"}
              data-active={settings.theme === "light"}
              onClick={() => onChange({ theme: "light" })}
            >
              <Sun size={15} strokeWidth={1.6} />
              Light
            </button>
          </div>
          <div className="axo-segmented axo-segmented-3" role="radiogroup" aria-label="Language">
            {([
              { id: "auto", label: "Auto" },
              { id: "id", label: "Indonesia" },
              { id: "en", label: "English" },
            ] as const).map((item) => (
              <button
                key={item.id}
                type="button"
                role="radio"
                aria-checked={settings.language === item.id}
                data-active={settings.language === item.id}
                onClick={() => onChange({ language: item.id })}
              >
                {item.label}
              </button>
            ))}
          </div>
        </div>
      </div>

      <div className="axo-section">
        <p className="axo-kicker">Memory</p>
        <MemoryVault />
      </div>

      <div className="axo-section">
        <p className="axo-kicker">Agent execution mode</p>
        <div className="axo-card axo-settings-card">
          <div className="axo-segmented axo-segmented-3" role="radiogroup" aria-label="Agent execution mode">
            {EXECUTION.map((item) => (
              <button
                key={item.id}
                type="button"
                role="radio"
                aria-checked={settings.execution === item.id}
                data-active={settings.execution === item.id}
                onClick={() => {
                  onChange({ execution: item.id });
                  void api.setExecution(item.id).catch(() => undefined);
                }}
              >
                {item.label}
              </button>
            ))}
          </div>
          <p className="axo-settings-hint">
            {EXECUTION.find((item) => item.id === settings.execution)?.hint}
          </p>
        </div>
      </div>

      <div className="axo-section">
        <p className="axo-kicker">FreeLLMAPI engine &amp; quota</p>
        <div className="axo-engine-choices">
          <button
            type="button"
            className="axo-engine-card"
            data-active={settings.engine === "zero-setup"}
            onClick={() => void chooseEngine("zero-setup")}
          >
            <span className="axo-engine-icon">
              <Layers size={16} strokeWidth={1.6} />
            </span>
            <strong>Zero-Setup</strong>
            <small>No API key. Axo routes across the built-in free pool in every mode.</small>
            {settings.engine === "zero-setup" ? (
              <span className="axo-engine-badge">
                <BadgeCheck size={12} strokeWidth={2.2} /> Active
              </span>
            ) : null}
          </button>
          <button
            type="button"
            className="axo-engine-card"
            data-active={settings.engine === "full"}
            onClick={() => void chooseEngine("full")}
          >
            <span className="axo-engine-icon">
              <Zap size={16} strokeWidth={1.9} />
            </span>
            <strong>Full Quota</strong>
            <small>Add free-tier keys for billions of tokens a month and failover.</small>
            {settings.engine === "full" ? (
              <span className="axo-engine-badge">
                <BadgeCheck size={12} strokeWidth={2.2} /> Active
              </span>
            ) : null}
          </button>
        </div>

        <div className="axo-card axo-settings-card">
          <div className="axo-quota-head">
            <span>
              <Gauge size={14} strokeWidth={1.9} />
              Monthly token budget
            </span>
            <strong>
              {budget > 0
                ? `${used.toLocaleString()} / ${budget.toLocaleString()}`
                : used.toLocaleString()}
            </strong>
          </div>
          <div className="axo-quota-bar">
            <span style={{ width: `${budget > 0 ? Math.max(percent, 1.5) : 0}%` }} />
          </div>
          <div className="axo-quota-meta">
            <span>{status ? `${status.models} models` : "…"} </span>
            <span>{status ? `${status.providers.length} providers` : "…"}</span>
            <span>{status ? `${status.usage.requests} requests` : "…"}</span>
          </div>

          <div className="axo-strategy-row" role="radiogroup" aria-label="Routing strategy">
            {STRATEGIES.map((item) => (
              <button
                key={item.id}
                type="button"
                role="radio"
                aria-checked={settings.strategy === item.id}
                className="axo-filter-pill"
                data-active={settings.strategy === item.id}
                onClick={() => void chooseStrategy(item.id)}
              >
                {item.label}
              </button>
            ))}
          </div>

          <ul className="axo-provider-list">
            {(status?.providers ?? []).slice(0, 6).map((provider) => (
              <li key={provider.id}>
                <span className="axo-provider-dot" data-status={provider.status} />
                <div>
                  <strong>{provider.label}</strong>
                  <small>
                    {provider.models} models ·{" "}
                    {provider.keyless ? "keyless" : `${provider.keys} keys`}
                  </small>
                </div>
                <span className="axo-provider-state">{provider.status.replace("-", " ")}</span>
              </li>
            ))}
          </ul>

          <div className="axo-key-form">
            <span className="axo-key-form-icon">
              <KeyRound size={15} strokeWidth={1.9} />
            </span>
            <select
              value={platform}
              aria-label="Provider"
              onChange={(event) => setPlatform(event.target.value)}
            >
              {PLATFORMS.map((item) => (
                <option key={item.id} value={item.id}>
                  {item.label}
                </option>
              ))}
            </select>
            <input
              value={secret}
              type="password"
              placeholder="Paste key"
              aria-label="Provider key"
              autoComplete="off"
              onChange={(event) => setSecret(event.target.value)}
            />
            <button
              type="button"
              className="axo-send"
              aria-label="Add key"
              disabled={busy || !secret.trim()}
              onClick={() => void addKey()}
            >
              <Plus size={16} strokeWidth={2.2} />
            </button>
          </div>

          {keys.length ? (
            <ul className="axo-key-list">
              {keys.map((key) => (
                <li key={key.id}>
                  <KeyRound size={13} strokeWidth={1.8} />
                  <strong>{key.platform}</strong>
                  <span>{key.label || `key ${key.id}`}</span>
                  <button
                    type="button"
                    className="axo-icon-btn"
                    aria-label={`Remove ${key.platform} key`}
                    onClick={async () => {
                      await api.removeKey(key.id).catch(() => undefined);
                      await load();
                    }}
                  >
                    <Trash2 size={13} strokeWidth={1.8} />
                  </button>
                </li>
              ))}
            </ul>
          ) : (
            <p className="axo-settings-hint">
              Keys are encrypted at rest by the Rust engine and never leave this device.
            </p>
          )}

          {error ? <p className="axo-settings-error">{error}</p> : null}
        </div>
      </div>

      <div className="axo-section">
        <p className="axo-kicker">AI Voice Call</p>
        <div className="axo-card axo-settings-card">
          <p className="axo-settings-hint">Pipecat Engine status</p>
          <button
            type="button"
            className="axo-filter-pill"
            onClick={async () => {
              try {
                const s = await api.voiceStatus(settings.pipecatUrl || undefined);
                alert(`Pipecat: ${s.mode} (${s.pipecat_online ? "online" : "offline"})`);
              } catch (e) {
                alert((e as Error).message);
              }
            }}
          >
            Check status
          </button>
          <input
            value={settings.pipecatUrl}
            placeholder="Pipecat Server URL (optional)"
            onChange={(e) => onChange({ pipecatUrl: e.target.value })}
          />
          <div className="axo-segmented" role="radiogroup" aria-label="Voice">
            {(["gadis", "ardi", "ava"] as const).map((v) => (
              <button
                key={v}
                type="button"
                role="radio"
                aria-checked={settings.voice === v}
                data-active={settings.voice === v}
                onClick={() => onChange({ voice: v })}
              >
                {v === "gadis" ? "Gadis" : v === "ardi" ? "Ardi" : "Ava"}
              </button>
            ))}
          </div>
          <button
            type="button"
            className="axo-send"
            onClick={() => void api.voiceTts("Halo, ini tes suara Axo.", settings.voice).catch(() => undefined)}
          >
            {ui.testVoice}
          </button>
          <div className="axo-ringtones" role="radiogroup" aria-label="Nada dering">
            {RINGTONES.map((tone) => (
              <div
                key={tone.id}
                className="axo-ringtone"
                data-active={settings.ringtone === tone.id}
              >
                <button
                  type="button"
                  className="axo-ringtone-play"
                  aria-label={`Dengarkan ${tone.name}`}
                  onClick={() => previewRingtone(tone.id)}
                >
                  <Play size={12} />
                </button>
                <button
                  type="button"
                  role="radio"
                  aria-checked={settings.ringtone === tone.id}
                  className="axo-ringtone-name"
                  onClick={() => onChange({ ringtone: tone.id })}
                >
                  {tone.name}
                </button>
                <span className="axo-ringtone-lic">
                  {tone.credit ? `${tone.credit} · ${tone.licence}` : tone.licence}
                </span>
              </div>
            ))}
          </div>
          <div className="axo-voice-switches">
            <label>
              <input
                type="checkbox"
                checked={settings.autoIncoming}
                onChange={(e) => onChange({ autoIncoming: e.target.checked })}
              />
              <span>{ui.autoIncoming}</span>
            </label>
            <label>
              <input
                type="checkbox"
                checked={settings.bargeIn}
                onChange={(e) => onChange({ bargeIn: e.target.checked })}
              />
              <span>{ui.bargeIn}</span>
            </label>
          </div>
        </div>
      </div>

      <div className="axo-section">
        <p className="axo-kicker">Updates</p>
        <UpdateCard tier={subscription?.tier ?? "free"} language={language} />
      </div>

      <div className="axo-section">
        <p className="axo-kicker">About</p>
        <button type="button" className="axo-card axo-settings-link" onClick={onOpenAbout}>
          <span>
            <strong>Axo by Exelyn Research</strong>
            <small>Version {APP_VERSION} · privacy, engine and licenses</small>
          </span>
          <ChevronRight size={16} strokeWidth={1.9} />
        </button>
      </div>
    </section>
  );
}
