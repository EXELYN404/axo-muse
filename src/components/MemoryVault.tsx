import { Pencil, Plus, Search, Trash2, X } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import type { MemoryFact } from "../../shared/types";
import { api } from "../lib/api";

const KINDS = ["fact", "preference", "person", "goal"] as const;

/**
 * The memory vault. Everything here lives in memory.db on this device; the
 * person can read, search, edit, add, and delete every fact Axo keeps.
 */
export function MemoryVault() {
  const [facts, setFacts] = useState<MemoryFact[]>([]);
  const [query, setQuery] = useState("");
  const [draft, setDraft] = useState("");
  const [kind, setKind] = useState<(typeof KINDS)[number]>("fact");
  const [editing, setEditing] = useState<{ id: string; body: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async (search: string) => {
    try {
      const result = await api.memory(search);
      setFacts(result.facts);
      setError(null);
    } catch (failure) {
      setError((failure as Error).message);
    }
  }, []);

  useEffect(() => {
    const timer = window.setTimeout(() => void load(query), 220);
    return () => window.clearTimeout(timer);
  }, [query, load]);

  const add = async () => {
    const body = draft.trim();
    if (!body || busy) return;
    setBusy(true);
    try {
      await api.addMemory(body, kind);
      setDraft("");
      await load(query);
    } catch (failure) {
      setError((failure as Error).message);
    } finally {
      setBusy(false);
    }
  };

  const save = async () => {
    if (!editing || busy) return;
    setBusy(true);
    try {
      await api.updateMemory(editing.id, editing.body);
      setEditing(null);
      await load(query);
    } catch (failure) {
      setError((failure as Error).message);
    } finally {
      setBusy(false);
    }
  };

  const remove = async (id: string) => {
    setBusy(true);
    try {
      await api.deleteMemory(id);
      await load(query);
    } catch (failure) {
      setError((failure as Error).message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="axo-card axo-memory">
      <label className="axo-memory-search">
        <Search size={14} strokeWidth={1.9} />
        <input
          value={query}
          placeholder="Search what Axo remembers"
          onChange={(event) => setQuery(event.target.value)}
        />
      </label>

      {facts.length === 0 ? (
        <p className="axo-settings-hint">
          Nothing yet. Say “ingat: …” in a chat, or add a fact below.
        </p>
      ) : (
        <ul className="axo-memory-list">
          {facts.map((fact) => (
            <li key={fact.id} className="axo-memory-row">
              {editing?.id === fact.id ? (
                <>
                  <input
                    className="axo-memory-edit"
                    value={editing.body}
                    onChange={(event) => setEditing({ id: fact.id, body: event.target.value })}
                    onKeyDown={(event) => {
                      if (event.key === "Enter") void save();
                      if (event.key === "Escape") setEditing(null);
                    }}
                  />
                  <button type="button" className="axo-icon-btn" onClick={() => void save()} aria-label="Save memory">
                    <Check />
                  </button>
                  <button type="button" className="axo-icon-btn" onClick={() => setEditing(null)} aria-label="Cancel">
                    <X size={14} strokeWidth={1.9} />
                  </button>
                </>
              ) : (
                <>
                  <span className="axo-memory-kind">{fact.kind}</span>
                  <span className="axo-memory-body">{fact.body}</span>
                  <button
                    type="button"
                    className="axo-icon-btn"
                    onClick={() => setEditing({ id: fact.id, body: fact.body })}
                    aria-label={`Edit ${fact.body}`}
                  >
                    <Pencil size={14} strokeWidth={1.9} />
                  </button>
                  <button
                    type="button"
                    className="axo-icon-btn"
                    onClick={() => void remove(fact.id)}
                    aria-label={`Delete ${fact.body}`}
                  >
                    <Trash2 size={14} strokeWidth={1.9} />
                  </button>
                </>
              )}
            </li>
          ))}
        </ul>
      )}

      <div className="axo-memory-add">
        <select value={kind} onChange={(event) => setKind(event.target.value as typeof kind)}>
          {KINDS.map((item) => (
            <option key={item} value={item}>
              {item}
            </option>
          ))}
        </select>
        <input
          value={draft}
          placeholder="Add something Axo should remember"
          onChange={(event) => setDraft(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter") void add();
          }}
        />
        <button type="button" className="axo-memory-add-btn" onClick={() => void add()} disabled={busy}>
          <Plus size={15} strokeWidth={2.2} />
          Add
        </button>
      </div>
      {error ? <p className="axo-msg-error">{error}</p> : null}
    </div>
  );
}

function Check() {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden="true">
      <path d="M20 6 9 17l-5-5" />
    </svg>
  );
}
