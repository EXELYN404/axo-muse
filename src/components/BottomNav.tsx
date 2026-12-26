import { FolderClosed, Globe2, MessageCircle, Settings2, Target } from "lucide-react";
import type { ComponentType } from "react";

export type TabId = "chat" | "projects" | "browser" | "goals" | "settings";

export const TABS: Array<{
  id: TabId;
  label: string;
  icon: ComponentType<{ size?: number; strokeWidth?: number }>;
}> = [
  { id: "chat", label: "Chat", icon: MessageCircle },
  { id: "projects", label: "Projects", icon: FolderClosed },
  { id: "browser", label: "Browser", icon: Globe2 },
  { id: "goals", label: "Goals", icon: Target },
  { id: "settings", label: "Settings", icon: Settings2 },
];

export function BottomNav({
  tab,
  onSelect,
}: {
  tab: TabId;
  onSelect: (tab: TabId) => void;
}) {
  return (
    <nav className="axo-tabbar" aria-label="Main navigation">
      {TABS.map(({ id, label, icon: Icon }) => (
        <button
          key={id}
          type="button"
          className="axo-tab"
          aria-current={tab === id ? "page" : undefined}
          onClick={() => onSelect(id)}
        >
          <Icon size={21} strokeWidth={tab === id ? 2 : 1.7} />
          <span>{label}</span>
        </button>
      ))}
    </nav>
  );
}
