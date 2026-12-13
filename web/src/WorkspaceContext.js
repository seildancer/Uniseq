import { createContext, useContext } from "react";

export const WorkspaceContext = createContext("");
export const NoteNavigationContext = createContext(null);

export function useWorkspaceRoot() {
  return useContext(WorkspaceContext);
}
