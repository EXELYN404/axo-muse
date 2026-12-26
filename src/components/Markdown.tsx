import { CodeHighlighter } from "@ant-design/x";
import { XMarkdown, type ComponentProps } from "@ant-design/x-markdown";
import katex from "katex";
import "katex/dist/katex.min.css";
import { Check, Copy } from "lucide-react";
import {
  lazy,
  Suspense,
  useEffect,
  useMemo,
  useState,
  type ComponentType,
  type ReactNode,
} from "react";
import { oneDark, oneLight } from "react-syntax-highlighter/dist/esm/styles/prism";

const LazyMermaid = lazy(async () => {
  const module = await import("@ant-design/x");
  return { default: module.Mermaid };
});

function textOf(node: ReactNode): string {
  if (node === null || node === undefined || typeof node === "boolean") return "";
  if (typeof node === "string" || typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(textOf).join("");
  if (typeof node === "object" && "props" in node) {
    return textOf((node as { props?: { children?: ReactNode } }).props?.children);
  }
  return "";
}

async function copyText(text: string) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const area = document.createElement("textarea");
    area.value = text;
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    const ok = document.execCommand("copy");
    area.remove();
    return ok;
  }
}

function useTheme(): "dark" | "light" {
  const [theme, setTheme] = useState<"dark" | "light">(() =>
    document.documentElement.dataset.theme === "light" ? "light" : "dark",
  );
  useEffect(() => {
    const root = document.documentElement;
    const observer = new MutationObserver(() =>
      setTheme(root.dataset.theme === "light" ? "light" : "dark"),
    );
    observer.observe(root, { attributes: true, attributeFilter: ["data-theme"] });
    return () => observer.disconnect();
  }, []);
  return theme;
}

function CodeBlock({
  language,
  text,
  theme,
}: {
  language: string;
  text: string;
  theme: "dark" | "light";
}) {
  const [copied, setCopied] = useState(false);
  const isMermaid = language.toLowerCase() === "mermaid";

  return (
    <div className="axo-code">
      <div className="axo-code-head">
        <span>{language || "text"}</span>
        <button
          type="button"
          className="axo-code-copy"
          aria-label="Copy code"
          onClick={async () => {
            if (await copyText(text)) {
              setCopied(true);
              window.setTimeout(() => setCopied(false), 1600);
            }
          }}
        >
          {copied ? <Check size={13} strokeWidth={2.4} /> : <Copy size={13} strokeWidth={1.9} />}
          <span>{copied ? "Copied" : "Copy"}</span>
        </button>
      </div>
      {isMermaid ? (
        <div className="axo-code-mermaid">
          <Suspense fallback={<pre className="axo-code-plain">{text}</pre>}>
            <LazyMermaid config={{ theme: theme === "dark" ? "dark" : "default" }}>
              {text}
            </LazyMermaid>
          </Suspense>
        </div>
      ) : (
        <CodeHighlighter
          lang={language || "text"}
          header={false}
          className="axo-code-highlighter"
          highlightProps={{
            style: theme === "dark" ? oneDark : oneLight,
            customStyle: { margin: 0, background: "transparent", padding: "12px 14px 14px" },
          }}
        >
          {text}
        </CodeHighlighter>
      )}
    </div>
  );
}

function CodeRenderer({
  children,
  lang,
  block,
  theme,
}: ComponentProps & { theme: "dark" | "light" }) {
  const text = textOf(children).replace(/\n$/, "");
  if (!block) {
    return <code className="axo-inline-code">{text}</code>;
  }
  const language = (lang ?? "").trim().split(/\s+/)[0] || "text";
  return <CodeBlock language={language} text={text} theme={theme} />;
}

function TableRenderer({ children }: ComponentProps) {
  return (
    <div className="axo-table-wrap">
      <table>{children}</table>
    </div>
  );
}

function componentsFor(theme: "dark" | "light"): Record<string, ComponentType<ComponentProps>> {
  return {
    code: (props: ComponentProps) => <CodeRenderer {...props} theme={theme} />,
    table: TableRenderer,
  };
}

// KaTeX keeps formulas rendered the way the original markdown pipeline did.
const KATEX_EXTENSION = {
  extensions: [
    {
      name: "inlineKatex",
      level: "inline" as const,
      start(src: string) {
        return src.indexOf("$");
      },
      tokenizer(src: string) {
        const match = /^\$([^$\n]+?)\$/.exec(src);
        if (!match) return undefined;
        try {
          return {
            type: "inlineKatex",
            raw: match[0],
            text: katex.renderToString(match[1], { throwOnError: false }),
          };
        } catch {
          return undefined;
        }
      },
      renderer(token: { text?: string }) {
        return token.text ?? "";
      },
    },
    {
      name: "blockKatex",
      level: "block" as const,
      start(src: string) {
        return src.indexOf("$$");
      },
      tokenizer(src: string) {
        const match = /^\$\$([\s\S]+?)\$\$/.exec(src);
        if (!match) return undefined;
        try {
          return {
            type: "blockKatex",
            raw: match[0],
            text: katex.renderToString(match[1], { displayMode: true, throwOnError: false }),
          };
        } catch {
          return undefined;
        }
      },
      renderer(token: { text?: string }) {
        return token.text ?? "";
      },
    },
  ],
};

export function Markdown({
  children,
  streaming = false,
}: {
  children: string;
  streaming?: boolean;
}) {
  const theme = useTheme();
  const components = useMemo(() => componentsFor(theme), [theme]);
  return (
    <div className="axo-prose markdown">
      <XMarkdown
        content={children}
        streaming={streaming}
        openLinksInNewTab
        components={components}
        config={KATEX_EXTENSION}
        rootClassName="axo-xmd"
      />
    </div>
  );
}
