// The document the surrounding panel is shown in, for overlays that portal to <body> (ui/Dialog).

import { createContext } from "react";

export const HostDocumentContext = createContext<Document | null>(null);
