import type { ReactNode } from "react";
import "./Message.css";

/** One shape for every full-area state: empty, no match, offline. */
export function Message(p: {
  tone?: "bad";
  icon: ReactNode;
  title: string;
  actions?: ReactNode;
  children: ReactNode;
}) {
  const tone = p.tone ?? "plain";
  return (
    <div className={`message message-${tone}`} role={tone === "bad" ? "alert" : "status"}>
      <span className="message-icon">{p.icon}</span>
      <h2>{p.title}</h2>
      <p>{p.children}</p>
      {p.actions && <div className="message-actions">{p.actions}</div>}
    </div>
  );
}
