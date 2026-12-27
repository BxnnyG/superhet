// Country of a broadcaster from the extended country code (ECC) and the first hex digit of its
// identifier (RDS PI, DAB EId/SId). The digit alone is ambiguous, so without an ECC there is no
// country. Europe and the Mediterranean only; unknown combinations give null.

/** ISO 3166 codes by ECC, indexed by the country digit 1..F ("" = not assigned here). */
const BY_ECC: Record<string, readonly string[]> = {
  E0: ["DE", "DZ", "AD", "IL", "IT", "BE", "RU", "PS", "AL", "AT", "HU", "MT", "DE", "", "EG"],
  E1: ["GR", "CY", "SM", "CH", "JO", "FI", "LU", "BG", "DK", "GI", "IQ", "GB", "LY", "RO", "FR"],
  E2: ["MA", "CZ", "PL", "VA", "SK", "SY", "TN", "", "LI", "IS", "MC", "LT", "RS", "ES", "NO"],
  E3: ["ME", "IE", "TR", "MK", "", "", "", "NL", "LV", "LB", "AZ", "HR", "KZ", "SE", "BY"],
  E4: ["MD", "EE", "KG", "", "", "UA", "XK", "PT", "SI", "AM", "", "GE", "", "", "BA"],
};

const names = new Intl.DisplayNames(["en"], { type: "region" });

/** "Germany" for ECC "E0" and an identifier starting with D or 1; null when not known. */
export function broadcastCountry(ecc: string | null, id: string | null): string | null {
  if (ecc === null || id === null || id === "") return null;
  const digit = Number.parseInt(id.charAt(0), 16);
  const code = digit > 0 ? BY_ECC[ecc.toUpperCase()]?.[digit - 1] : undefined;
  return code ? (names.of(code) ?? code) : null;
}
