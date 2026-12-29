import { createContext, useContext, useMemo, type ReactNode } from "react";
import { useContactNamesQuery } from "@/hooks/queries/useContactsQuery";

const NO_NAMES: ReadonlyMap<string, string> = new Map();
const ContactNamesContext = createContext(NO_NAMES);

/** Loads the contact names once for all rows, so no row queries on its own. */
export function ContactNamesProvider({ children }: { children: ReactNode }) {
  const { data = NO_NAMES } = useContactNamesQuery();
  return <ContactNamesContext.Provider value={data}>{children}</ContactNamesContext.Provider>;
}

export interface ContactNames {
  /** What to call a correspondent: name in the mail, else saved contact, else address. */
  nameOf: (name: string | null | undefined, address: string) => string;
  /** The same with the address, for tooltips. */
  fullNameOf: (name: string | null | undefined, address: string) => string;
}

export function useContactNames(): ContactNames {
  const names = useContext(ContactNamesContext);
  return useMemo(() => {
    const nameOf: ContactNames["nameOf"] = (name, address) => {
      const normalizedAddress = address.trim().toLowerCase();
      const ownName = name?.trim() ?? "";
      // Some servers repeat the address as the name.
      if (ownName && ownName.toLowerCase() !== normalizedAddress) return ownName;
      return names.get(normalizedAddress) ?? (address || ownName);
    };
    return {
      nameOf,
      fullNameOf: (name, address) => {
        const shown = nameOf(name, address);
        return address && shown !== address ? `${shown} <${address}>` : shown;
      },
    };
  }, [names]);
}
