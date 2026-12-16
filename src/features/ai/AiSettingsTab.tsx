import TranslateTab from "@/features/settings/TranslateTab";
import AssistantSettingsTab from "@/features/agent/AssistantSettingsTab";
import ConnectionsSection from "./ConnectionsSection";
import "./ai.css";

/** Settings → AI & Translation (#156): connections are set up once, then
 *  translation and the assistant each choose a model from them. */
export default function AiSettingsTab() {
  return (
    <div className="ai-settings">
      <ConnectionsSection />
      <TranslateTab />
      <AssistantSettingsTab />
    </div>
  );
}
