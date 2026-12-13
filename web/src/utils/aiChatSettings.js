const OPENAI_KEY_STORAGE_KEY = "aiChatOpenAiApiKey";
const MODEL_CACHE_STORAGE_KEY = "aiChatModelCatalog";
const SPLIT_ENABLED_STORAGE_KEY = "aiChatSplitEnabled";

export function readAiChatSplitEnabled(storage) {
  try {
    return storage.getItem(SPLIT_ENABLED_STORAGE_KEY) === "true";
  } catch {
    return false;
  }
}

export function saveAiChatSplitEnabled(storage, enabled) {
  try {
    storage.setItem(SPLIT_ENABLED_STORAGE_KEY, String(enabled));
  } catch {
    // Keep the layout usable for this session when storage is unavailable.
  }
}

export function readCachedAiChatModels(storage) {
  try {
    const models = JSON.parse(storage.getItem(MODEL_CACHE_STORAGE_KEY));
    return Array.isArray(models) && models.every((model) => typeof model === "string")
      ? models
      : null;
  } catch {
    return null;
  }
}

export function cacheAiChatModels(storage, models) {
  try {
    if (models === null) storage.removeItem(MODEL_CACHE_STORAGE_KEY);
    else storage.setItem(MODEL_CACHE_STORAGE_KEY, JSON.stringify(models));
  } catch {
    // Model discovery can run without local storage.
  }
}

export async function loadAiChatApiKey(invoke, storage) {
  const savedKey = await invoke("get_ai_chat_api_key");
  if (savedKey !== null) return savedKey;

  // Move existing OpenAI keys out of WebView storage after a successful disk save.
  let previousKey = "";
  try {
    previousKey = storage.getItem(OPENAI_KEY_STORAGE_KEY) ?? "";
  } catch {
    return "";
  }
  if (previousKey) await saveAiChatApiKey(invoke, storage, previousKey);
  return previousKey.trim();
}

export async function saveAiChatApiKey(invoke, storage, apiKey) {
  await invoke("set_ai_chat_api_key", { apiKey: apiKey.trim() });
  try {
    storage.removeItem(OPENAI_KEY_STORAGE_KEY);
  } catch {
    // The native store is authoritative even if WebView cleanup is unavailable.
  }
}
