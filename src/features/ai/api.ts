import { invoke } from "@tauri-apps/api/core";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { agentModelKey } from "@/features/agent/model-api";

/** Where people see and manage their ChatGPT plan's usage. */
export const CHATGPT_USAGE_URL = "https://chatgpt.com/settings/usage";

/** Mirrors `commands::model_connections::ChatGptAccountView`. */
export interface ChatGptAccount {
  signedIn: boolean;
  email: string;
  /** The user allowed Pebble to use their plan. */
  planUse: boolean;
}

/** Mirrors `commands::model_connections::ConnectionView` (no key or token, ever). */
export interface ModelConnection {
  id: string;
  name: string;
  kind: "openai_compatible" | "chatgpt";
  endpoint: string;
  hasApiKey: boolean;
  local: boolean;
  usedBy: Array<"assistant" | "translate">;
  chatgpt: ChatGptAccount | null;
}

export interface ConnectionsView {
  connections: ModelConnection[];
  chatgptWelcomePending: boolean;
}

export interface ModelOption {
  id: string;
  label: string;
}

/** What removing a connection did (`commands::model_connections::RemovedConnection`). */
export interface RemovedConnection {
  /** False when Pebble signed out of ChatGPT here but OpenAI didn't confirm
   *  revoking its access: the user should disconnect Pebble in ChatGPT. */
  revocationConfirmed: boolean;
}

export interface ConnectionTest {
  ok: boolean;
  latencyMs: number;
  message: string;
}

export const CHATGPT_CONNECTION_ID = "chatgpt";

export const connectionsKey = ["ai", "connections"] as const;
export const modelsKey = (id: string) => ["ai", "models", id] as const;

export const getModelConnections = () => invoke<ConnectionsView>("get_model_connections");
export const saveModelConnection = (input: { id?: string; name: string; endpoint: string; apiKey?: string; clearApiKey?: boolean }) =>
  invoke<ModelConnection>("save_model_connection", {
    id: input.id ?? null,
    name: input.name,
    endpoint: input.endpoint,
    apiKey: input.apiKey ?? null,
    clearApiKey: input.clearApiKey ?? null,
  });
export const removeModelConnection = (id: string) => invoke<RemovedConnection>("remove_model_connection", { id });
export const listConnectionModels = (id: string) => invoke<ModelOption[]>("list_connection_models", { id });
export const testModelConnection = (input: { id?: string; endpoint?: string; apiKey?: string }) =>
  invoke<ConnectionTest>("test_model_connection", {
    id: input.id ?? null,
    endpoint: input.endpoint ?? null,
    apiKey: input.apiKey ?? null,
  });
export const chatgptSignIn = (newAccount = false) => invoke<ConnectionsView>("chatgpt_sign_in", { newAccount });
export const chatgptCancelSignIn = () => invoke<void>("chatgpt_cancel_sign_in");
export const chatgptSignOut = () => invoke<RemovedConnection>("chatgpt_sign_out");
export const chatgptAckWelcome = () => invoke<void>("chatgpt_ack_welcome");

export function openExternal(url: string) {
  invoke("open_external_url", { url }).catch((err) => console.warn("Failed to open external URL", err));
}

export function useModelConnections() {
  return useQuery({ queryKey: connectionsKey, queryFn: getModelConnections });
}

/** The models a connection offers; empty while unknown (type a name instead). */
export function useConnectionModels(id: string | null | undefined) {
  return useQuery({
    queryKey: modelsKey(id ?? ""),
    queryFn: () => listConnectionModels(id!),
    enabled: !!id,
    retry: false,
    staleTime: 5 * 60 * 1000,
  });
}

export function useConnectionMutations() {
  const queryClient = useQueryClient();
  const refresh = () => {
    void queryClient.invalidateQueries({ queryKey: connectionsKey });
    void queryClient.invalidateQueries({ queryKey: agentModelKey });
    void queryClient.invalidateQueries({ queryKey: ["ai", "models"] });
    // Removing the connection translation uses deletes its config.
    void queryClient.invalidateQueries({ queryKey: ["translate", "config"] });
  };
  return {
    save: useMutation({ mutationFn: saveModelConnection, onSettled: refresh }),
    remove: useMutation({ mutationFn: removeModelConnection, onSettled: refresh }),
    test: useMutation({ mutationFn: testModelConnection }),
    signIn: useMutation({ mutationFn: (newAccount: boolean) => chatgptSignIn(newAccount), onSettled: refresh }),
    cancelSignIn: useMutation({ mutationFn: chatgptCancelSignIn }),
    signOut: useMutation({ mutationFn: chatgptSignOut, onSettled: refresh }),
    ackWelcome: useMutation({ mutationFn: chatgptAckWelcome, onSettled: refresh }),
  };
}

/** A chat or translation error that is about the ChatGPT plan's usage limit. */
export function isUsageLimitError(message: string | null | undefined) {
  return !!message && message.includes(CHATGPT_USAGE_URL);
}
