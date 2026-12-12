import { createContext, useContext } from "react";

export const WorkspaceContext = createContext("");

export function useWorkspaceRoot() {
  return useContext(WorkspaceContext);
}

// Shared by Page and Stream editors. The cursor stays in a ref so that moving
// it never causes a workspace re-render.
export const NoteNavigationContext = createContext(null);
