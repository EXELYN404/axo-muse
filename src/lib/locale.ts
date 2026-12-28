import type { SubscriptionStatus } from "../../shared/types";

/**
 * The language the interface is being read in. Prices follow it, so a person in
 * Indonesia sees rupiah and a person elsewhere sees dollars.
 */
export type Language = "id" | "en";

export function detectLanguage(): Language {
  if (typeof navigator === "undefined") return "en";
  const tags = [navigator.language, ...(navigator.languages ?? [])];
  return tags.some((tag) => tag?.toLowerCase().startsWith("id")) ? "id" : "en";
}

export function resolveLanguage(preference: "auto" | Language): Language {
  return preference === "auto" ? detectLanguage() : preference;
}

export type PlanCopy = {
  language: Language;
  price: string;
  compareAt: string;
  period: string;
  badge: string;
  upgrade: string;
  features: string[];
  deviceTitle: string;
  deviceHint: string;
  copy: string;
  copied: string;
  pay: string;
  payRenew: string;
  verifyPlaceholder: string;
  verify: string;
  verifying: string;
  activeUntil: (date: string) => string;
  freeNote: string;
  freeQuota: (used: number, limit: number) => string;
  checkoutHint: string;
};

const FEATURES_ID = [
  "AI Voice Call Tanpa Batas (24 jam + semua suara natural)",
  "Smart Morning & Evening Briefing Call (laporan pagi & malam otomatis)",
  "Unlimited Background Autopilot (agen otonom terjadwal + telepon laporan selesai)",
  "Axo DocVault & Voice Co-Editing (audit lintas dokumen & revisi file saat menelepon)",
  "Priority Instant In-App Updates (akses pembaruan tercepat langsung di dalam aplikasi)",
];

const FEATURES_EN = [
  "Unlimited AI Voice Call (24 hours a day, every natural voice)",
  "Smart Morning & Evening Briefing Call (automatic day and night reports)",
  "Unlimited Background Autopilot (scheduled autonomous agents that call you back)",
  "Axo DocVault & Voice Co-Editing (cross-document audit and file edits mid-call)",
  "Priority Instant In-App Updates (day-zero builds delivered inside the app)",
];

export function planCopy(language: Language): PlanCopy {
  if (language === "id") {
    return {
      language,
      price: "Rp 40.000",
      compareAt: "Rp 99.000",
      period: "/ bulan",
      badge: "8 Axo Pass • Hemat 60%",
      upgrade: "Upgrade ke Pro",
      features: FEATURES_ID,
      deviceTitle: "Device ID perangkat ini",
      deviceHint:
        "Tempel Device ID ini di kolom Pesan Dukungan saat membayar, supaya satu pembayaran terkunci untuk satu perangkat.",
      copy: "Salin",
      copied: "Tersalin",
      pay: "Bayar Rp 40.000 via Trakteer",
      payRenew: "Perpanjang Rp 40.000 via Trakteer",
      verifyPlaceholder: "Masukkan Order ID atau Email Trakteer",
      verify: "Verifikasi & Aktifkan",
      verifying: "Memverifikasi…",
      activeUntil: (date) => `Axo Pro aktif sampai ${date}`,
      freeNote: "Kamu memakai Axo Free.",
      freeQuota: (used, limit) => `Voice Call hari ini ${used}/${limit}`,
      checkoutHint: "1 Axo Pass = Rp 5.000, jadi 8 pass = Rp 40.000 untuk 30 hari.",
    };
  }
  return {
    language,
    price: "$2.99",
    compareAt: "$6.99",
    period: "/ month",
    badge: "Save 57%",
    upgrade: "Upgrade to Pro",
    features: FEATURES_EN,
    deviceTitle: "This device's Device ID",
    deviceHint:
      "Paste this Device ID into the Trakteer support message so one payment stays locked to one device.",
    copy: "Copy",
    copied: "Copied",
    pay: "Pay $2.99 via Trakteer",
    payRenew: "Renew for $2.99 via Trakteer",
    verifyPlaceholder: "Enter your Trakteer order ID or email",
    verify: "Verify & activate",
    verifying: "Verifying…",
    activeUntil: (date) => `Axo Pro is active until ${date}`,
    freeNote: "You are on Axo Free.",
    freeQuota: (used, limit) => `Voice calls today ${used}/${limit}`,
    checkoutHint: "One Axo Pass is Rp 5.000, so 8 passes make Rp 40.000 for 30 days.",
  };
}

/**
 * Small interface strings that sit beside the plan card. Keeping them here means
 * an English build never shows an Indonesian label and the reverse.
 */
export type UiCopy = {
  testVoice: string;
  autoIncoming: string;
  bargeIn: string;
  checkUpdates: string;
};

export function uiCopy(language: Language): UiCopy {
  if (language === "id") {
    return {
      testVoice: "Tes Suara",
      autoIncoming: "Panggilan Masuk Otomatis dari Goals",
      bargeIn: "Barge-In",
      checkUpdates: "Periksa Pembaruan",
    };
  }
  return {
    testVoice: "Test voice",
    autoIncoming: "Incoming calls from Goals",
    bargeIn: "Barge-in",
    checkUpdates: "Check for updates",
  };
}

export function pillLabel(status: SubscriptionStatus | null, language: Language) {
  const copy = planCopy(language);
  if (status?.tier === "pro") return { tier: "pro" as const, text: "Axo Pro", hint: "" };
  const short = language === "id" ? "Upgrade" : "Upgrade";
  return { tier: "free" as const, text: "Axo Free", hint: short, long: copy.upgrade };
}
