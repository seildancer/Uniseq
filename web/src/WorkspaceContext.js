import { createContext, useContext } from "react";

export const WorkspaceContext = createContext("");

export function useWorkspaceRoot() {
  return useContext(WorkspaceContext);
}

// Used only when navigating from an answer to its cited source.
export const NoteNavigationContext = createContext(null);
