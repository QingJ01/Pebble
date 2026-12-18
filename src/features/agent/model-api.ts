import { invoke } from "@tauri-apps/api/core";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";

/** Mirrors `commands::agent_model::AgentModelView` (no API key, ever). */
export interface AgentModel {
  configured: boolean;
  /** The shared model connection it runs on (Settings → AI & Translation). */
  connectionId: string;
  connectionName: string;
  endpoint: string;
  model: string;
  hasApiKey: boolean;
  local: boolean;
  /** It runs on the user's ChatGPT plan. */
  chatgpt: boolean;
  /** Automatic work (notification triage, summaries) may use it: never the ChatGPT plan. */
  background: boolean;
}

export interface AgentModelTest {
  ok: boolean;
  latencyMs: number;
  message: string;
}

export const agentModelKey = ["agent", "model"] as const;

export const getAgentModel = () => invoke<AgentModel>("get_agent_model");
export const setAgentModel = (input: { connectionId: string; model: string }) =>
  invoke<AgentModel>("set_agent_model", { connectionId: input.connectionId, model: input.model });
export const clearAgentModel = () => invoke<void>("clear_agent_model");
export const testAgentModel = (input: { connectionId?: string; model?: string }) =>
  invoke<AgentModelTest>("test_agent_model", {
    connectionId: input.connectionId ?? null,
    model: input.model ?? null,
  });

export function useAgentModel() {
  return useQuery({ queryKey: agentModelKey, queryFn: getAgentModel });
}

export function useAgentModelMutations() {
  const queryClient = useQueryClient();
  const refresh = () => {
    void queryClient.invalidateQueries({ queryKey: agentModelKey });
    void queryClient.invalidateQueries({ queryKey: ["ai", "connections"] });
  };
  return {
    save: useMutation({ mutationFn: setAgentModel, onSettled: refresh }),
    clear: useMutation({ mutationFn: clearAgentModel, onSettled: refresh }),
    test: useMutation({ mutationFn: testAgentModel }),
  };
}
