// Names for the numeric codes of RDS: language codes (group 1A), RadioText Plus content types
// and the application ids of open data applications.

const LANGUAGES = (
  "Albanian Breton Catalan Croatian Welsh Czech Danish German English Spanish Esperanto " +
  "Estonian Basque Faroese French Frisian Irish Gaelic Galician Icelandic Italian Lappish " +
  "Latin Latvian Luxembourgish Lithuanian Hungarian Maltese Dutch Norwegian Occitan Polish " +
  "Portuguese Romanian Romansh Serbian Slovak Slovene Finnish Swedish Turkish Flemish Walloon"
).split(" ");

export const languageName = (code: number): string => LANGUAGES[code - 1] ?? `code ${code}`;

const CONTENT = [
  "",
  "Title",
  "Album",
  "Track",
  "Artist",
  "Composition",
  "Movement",
  "Conductor",
  "Composer",
  "Band",
  "Comment",
  "Genre",
  "News",
  "Local news",
  "Stock market",
  "Sport",
  "Lottery",
  "Horoscope",
  "Daily diversion",
  "Health",
  "Event",
  "Scene",
  "Cinema",
  "TV",
  "Date and time",
  "Weather",
  "Traffic",
  "Alarm",
  "Advertisement",
  "Website",
  "Info",
  "Station name",
  "Station name (long)",
  "Programme now",
  "Programme next",
  "Programme part",
  "Host",
  "Editorial staff",
  "Frequency",
  "Homepage",
  "Sub-channel",
  "Hotline",
  "Studio phone",
  "Phone",
  "Studio SMS",
  "SMS",
  "Hotline e-mail",
  "Studio e-mail",
  "E-mail",
  "MMS number",
  "Chat",
  "Chat centre",
  "Vote question",
  "Vote centre",
];
const CONTENT_HIGH: Record<number, string> = {
  59: "Place",
  60: "Appointment",
  61: "Identifier",
  62: "Purchase",
  63: "Get data",
};

export const contentName = (type: number): string =>
  CONTENT[type] || CONTENT_HIGH[type] || `Tag ${type}`;

const APPLICATIONS: Record<string, string> = {
  "4BD7": "RadioText Plus",
  "6552": "Enhanced RadioText",
  CD46: "TMC traffic messages",
  CD47: "TMC traffic messages",
};

export const applicationName = (aid: string): string => APPLICATIONS[aid] ?? "Data application";
