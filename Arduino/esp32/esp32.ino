#include <Arduino.h>
#include <WiFi.h>
#include <WebServer.h>
#include <WiFiUdp.h>
#include <ESPmDNS.h>
#include <Preferences.h>
#include <Update.h>
#include <HTTPClient.h>
#include <NetworkClientSecure.h>
#include <FastLED.h>

#define MAX_LEDS 300
#define UDP_PORT 4210
#define UDP_TIMEOUT_MS 1000UL
#define BOOT_BUTTON_PIN 0
#define BOOT_RESET_HOLD_MS 3000UL

static const int ALLOWED_PINS[] = {4, 16, 17, 18, 21, 23};
static const size_t ALLOWED_PIN_COUNT = sizeof(ALLOWED_PINS) / sizeof(ALLOWED_PINS[0]);

const char* FIRMWARE_VERSION = "2.1.0";
const char* MDNS_NAME = "Aurapro";
const char* AP_SSID = "Aura Pro";
const char* AP_PASS = "Aura1234";

const char* GITHUB_OWNER = "ganithpasindu";
const char* GITHUB_REPO  = "Aura-Pro";
const char* BIN_ASSET_NAME = "aura_pro_esp32.bin";

Preferences prefs;
WebServer server(80);
WiFiUDP udp;

CRGB ledsPin4[MAX_LEDS];
CRGB ledsPin16[MAX_LEDS];
CRGB ledsPin17[MAX_LEDS];
CRGB ledsPin18[MAX_LEDS];
CRGB ledsPin21[MAX_LEDS];
CRGB ledsPin23[MAX_LEDS];

String savedSsid = "";
String savedPass = "";
int savedPin = 0;
bool apModeActive = false;

unsigned long bootPressStartMs = 0;
bool bootResetTriggered = false;

unsigned long lastUdpActivityMs = 0;
bool udpTimedOut = false;

// OTA Status & Progress state (protected by mutex)
portMUX_TYPE otaMux = portMUX_INITIALIZER_UNLOCKED;
volatile bool otaRunning = false;
volatile bool otaDone = false;
volatile float otaProgress = 0.0f;
volatile float otaDlProgress = 0.0f;
volatile float otaFlashProgress = 0.0f;
volatile unsigned long otaStartMs = 0;
String otaState = "idle"; // "idle", "checking", "downloading", "flashing", "done", "error"
String otaMessage = "Ready";
String otaLatestVersion = "";
bool otaUpdateAvailable = false;
bool otaTriggerPending = false;

void setOtaStatus(
  const char* state,
  float progress,
  float dlProg,
  float flashProg,
  const String& msg,
  bool running,
  bool done
) {
  portENTER_CRITICAL(&otaMux);
  otaState = String(state);
  otaProgress = constrain(progress, 0.0f, 1.0f);
  otaDlProgress = constrain(dlProg, 0.0f, 1.0f);
  otaFlashProgress = constrain(flashProg, 0.0f, 1.0f);
  otaMessage = msg;
  otaRunning = running;
  otaDone = done;
  portEXIT_CRITICAL(&otaMux);
}

int parseVersionPart(const String& ver, int index) {
  int start = 0;
  int currentIdx = 0;
  while (start <= (int)ver.length()) {
    int dot = ver.indexOf('.', start);
    String part = (dot < 0) ? ver.substring(start) : ver.substring(start, dot);
    if (currentIdx == index) {
      return part.toInt();
    }
    if (dot < 0) break;
    start = dot + 1;
    currentIdx++;
  }
  return 0;
}

// returns >0 if remote > local, 0 if equal, <0 if remote < local
int compareSemver(const String& remoteRaw, const String& localRaw) {
  String r = remoteRaw;
  String l = localRaw;
  r.trim();
  l.trim();
  if (r.startsWith("v") || r.startsWith("V")) r.remove(0, 1);
  if (l.startsWith("v") || l.startsWith("V")) l.remove(0, 1);

  int rPlus = r.indexOf('+');
  if (rPlus >= 0) r = r.substring(0, rPlus);
  int rDash = r.indexOf('-');
  if (rDash >= 0) r = r.substring(0, rDash);

  int lPlus = l.indexOf('+');
  if (lPlus >= 0) l = l.substring(0, lPlus);
  int lDash = l.indexOf('-');
  if (lDash >= 0) l = l.substring(0, lDash);

  for (int i = 0; i < 3; i++) {
    int rv = parseVersionPart(r, i);
    int lv = parseVersionPart(l, i);
    if (rv > lv) return 1;
    if (rv < lv) return -1;
  }
  return 0;
}

String extractJsonStringField(const String& json, const String& key) {
  String pattern = "\"" + key + "\"";
  int searchFrom = 0;
  while (searchFrom < (int)json.length()) {
    int keyPos = json.indexOf(pattern, searchFrom);
    if (keyPos < 0) return "";
    int colonPos = json.indexOf(":", keyPos + (int)pattern.length());
    if (colonPos < 0) return "";

    int i = colonPos + 1;
    while (i < (int)json.length() && (json[i] == ' ' || json[i] == '\t' || json[i] == '\r' || json[i] == '\n')) {
      i++;
    }
    if (i >= (int)json.length() || json[i] != '"') {
      searchFrom = colonPos + 1;
      continue;
    }

    i++; // skip opening quote
    String out = "";
    while (i < (int)json.length()) {
      char c = json[i];
      if (c == '\\' && i + 1 < (int)json.length()) {
        char next = json[i + 1];
        if (next == '"' || next == '\\' || next == '/') {
          out += next;
        } else if (next == 'n') {
          out += '\n';
        } else if (next == 'r') {
          out += '\r';
        } else if (next == 't') {
          out += '\t';
        } else {
          out += next;
        }
        i += 2;
      } else if (c == '"') {
        return out;
      } else {
        out += c;
        i++;
      }
    }
    return out;
  }
  return "";
}

String jsonEscape(const String& s) {
  String out = "";
  out.reserve(s.length() + 4);
  for (size_t i = 0; i < s.length(); i++) {
    char c = s[i];
    if (c == '"' || c == '\\') {
      out += '\\';
      out += c;
    } else if (c == '\n') {
      out += "\\n";
    } else if (c == '\r') {
      // skip CR
    } else if ((uint8_t)c >= 32) {
      out += c;
    }
  }
  return out;
}

bool isAllowedPin(int pin) {
  for (size_t i = 0; i < ALLOWED_PIN_COUNT; i++) {
    if (ALLOWED_PINS[i] == pin) {
      return true;
    }
  }
  return false;
}

CRGB* bufferForPin(int pin) {
  switch (pin) {
    case 4:  return ledsPin4;
    case 16: return ledsPin16;
    case 17: return ledsPin17;
    case 18: return ledsPin18;
    case 21: return ledsPin21;
    case 23: return ledsPin23;
    default: return nullptr;
  }
}

void clearAllPinBuffers() {
  for (size_t b = 0; b < ALLOWED_PIN_COUNT; b++) {
    CRGB* buf = bufferForPin(ALLOWED_PINS[b]);
    if (buf != nullptr) {
      for (int i = 0; i < MAX_LEDS; i++) {
        buf[i] = CRGB::Black;
      }
    }
  }
}

void initAllLedStrips() {
  FastLED.addLeds<WS2812B, 4, GRB>(ledsPin4, MAX_LEDS);
  FastLED.addLeds<WS2812B, 16, GRB>(ledsPin16, MAX_LEDS);
  FastLED.addLeds<WS2812B, 17, GRB>(ledsPin17, MAX_LEDS);
  FastLED.addLeds<WS2812B, 18, GRB>(ledsPin18, MAX_LEDS);
  FastLED.addLeds<WS2812B, 21, GRB>(ledsPin21, MAX_LEDS);
  FastLED.addLeds<WS2812B, 23, GRB>(ledsPin23, MAX_LEDS);
  clearAllPinBuffers();
  FastLED.show();
}

void saveConfig(const String& ssid, const String& pass, int pin) {
  prefs.begin("ambilight", false);
  prefs.putString("ssid", ssid);
  prefs.putString("pass", pass);
  if (isAllowedPin(pin)) {
    prefs.putInt("pin", pin);
  }
  prefs.putBool("configured", true);
  prefs.end();
}

void updateSavedPinOnly(int pin) {
  if (!isAllowedPin(pin)) return;
  savedPin = pin;
  prefs.begin("ambilight", false);
  prefs.putInt("pin", savedPin);
  prefs.end();
}

void clearConfigAndReboot() {
  prefs.begin("ambilight", false);
  prefs.clear();
  prefs.end();
  delay(200);
  ESP.restart();
}

void checkBootButtonReset() {
  if (digitalRead(BOOT_BUTTON_PIN) == LOW) {
    unsigned long now = millis();
    if (bootPressStartMs == 0) {
      bootPressStartMs = now;
    } else if (!bootResetTriggered && (now - bootPressStartMs >= BOOT_RESET_HOLD_MS)) {
      bootResetTriggered = true;
      clearAllPinBuffers();
      CRGB* pinBuf = bufferForPin(savedPin);
      if (pinBuf != nullptr) {
        for (int i = 0; i < MAX_LEDS; i++) {
          pinBuf[i] = CRGB::Magenta;
        }
      }
      FastLED.show();
      clearConfigAndReboot();
    }
  } else {
    bootPressStartMs = 0;
    bootResetTriggered = false;
  }
}

bool fetchLatestGitHubRelease(String& outTag, String& outNotes, String& outErr) {
  if (WiFi.status() != WL_CONNECTED) {
    outErr = "ESP32 Wi-Fi not connected";
    return false;
  }

  NetworkClientSecure client;
  client.setInsecure();

  HTTPClient apiHttp;
  apiHttp.setFollowRedirects(HTTPC_FORCE_FOLLOW_REDIRECTS);
  apiHttp.addHeader("User-Agent", "aura-pro-esp32-ota");
  apiHttp.setTimeout(20000);

  String apiUrl = "https://api.github.com/repos/" + String(GITHUB_OWNER) + "/" +
                  String(GITHUB_REPO) + "/releases/latest";

  if (!apiHttp.begin(client, apiUrl)) {
    outErr = "Failed to connect GitHub API";
    return false;
  }

  int code = apiHttp.GET();
  if (code != HTTP_CODE_OK) {
    outErr = "GitHub API HTTP " + String(code);
    apiHttp.end();
    return false;
  }

  String payload = apiHttp.getString();
  apiHttp.end();

  outTag = extractJsonStringField(payload, "tag_name");
  outNotes = extractJsonStringField(payload, "body");
  if (outTag.length() == 0) {
    outErr = "Release tag_name not found";
    return false;
  }
  return true;
}

void runGitHubOtaJob() {
  otaStartMs = millis();
  setOtaStatus("checking", 0.05f, 0.05f, 0.0f, "Checking GitHub release...", true, false);

  String tagName = "";
  String notes = "";
  String err = "";
  if (!fetchLatestGitHubRelease(tagName, notes, err)) {
    setOtaStatus("error", 0.0f, 0.0f, 0.0f, err, false, true);
    return;
  }

  bool isNewer = compareSemver(tagName, String(FIRMWARE_VERSION)) > 0;
  portENTER_CRITICAL(&otaMux);
  otaLatestVersion = tagName;
  otaUpdateAvailable = isNewer;
  portEXIT_CRITICAL(&otaMux);

  if (!isNewer) {
    setOtaStatus(
      "done",
      1.0f,
      1.0f,
      1.0f,
      "Already on latest firmware (v" + String(FIRMWARE_VERSION) + ")",
      false,
      true
    );
    return;
  }

  setOtaStatus(
    "downloading",
    0.10f,
    0.15f,
    0.0f,
    "Downloading " + String(BIN_ASSET_NAME) + " (" + tagName + ")...",
    true,
    false
  );

  NetworkClientSecure client;
  client.setInsecure();

  String binUrl = "https://github.com/" + String(GITHUB_OWNER) + "/" +
                  String(GITHUB_REPO) + "/releases/download/" + tagName + "/" +
                  String(BIN_ASSET_NAME);

  HTTPClient binHttp;
  binHttp.setFollowRedirects(HTTPC_FORCE_FOLLOW_REDIRECTS);
  binHttp.addHeader("User-Agent", "aura-pro-esp32-ota");
  binHttp.setTimeout(90000);

  if (!binHttp.begin(client, binUrl)) {
    setOtaStatus("error", 0.0f, 0.0f, 0.0f, "Failed to start firmware download", false, true);
    return;
  }

  int binCode = binHttp.GET();
  if (binCode != HTTP_CODE_OK) {
    String dlErr = "Firmware download HTTP " + String(binCode);
    binHttp.end();
    setOtaStatus("error", 0.0f, 0.0f, 0.0f, dlErr, false, true);
    return;
  }

  int totalLen = binHttp.getSize();
  size_t beginLen = (totalLen > 0) ? (size_t)totalLen : UPDATE_SIZE_UNKNOWN;

  if (!Update.begin(beginLen)) {
    binHttp.end();
    setOtaStatus("error", 0.0f, 0.0f, 0.0f, "Update.begin failed", false, true);
    return;
  }

  setOtaStatus("flashing", 0.15f, 1.0f, 0.05f, "Flashing firmware to ESP32...", true, false);

  WiFiClient* stream = binHttp.getStreamPtr();
  uint8_t buf[1024];
  size_t writtenTotal = 0;
  unsigned long lastPacketMs = millis();
  unsigned long lastReportMs = 0;

  while (binHttp.connected() || stream->available() > 0) {
    int avail = stream->available();
    if (avail > 0) {
      int toRead = min((int)sizeof(buf), avail);
      int n = stream->readBytes(buf, toRead);
      if (n > 0) {
        size_t w = Update.write(buf, (size_t)n);
        if (w != (size_t)n) {
          Update.abort();
          binHttp.end();
          setOtaStatus("error", 0.0f, 1.0f, 0.0f, "Flash write error", false, true);
          return;
        }
        writtenTotal += w;
        lastPacketMs = millis();

        unsigned long now = millis();
        if (now - lastReportMs >= 150) {
          lastReportMs = now;
          float ratio = 0.5f;
          if (totalLen > 0) {
            ratio = constrain((float)writtenTotal / (float)totalLen, 0.0f, 1.0f);
          }
          float prog = 0.15f + ratio * 0.84f;
          setOtaStatus(
            "flashing",
            prog,
            1.0f,
            ratio,
            "Flashing firmware (" + tagName + ")...",
            true,
            false
          );
        }
      }
    } else {
      if (totalLen > 0 && (int)writtenTotal >= totalLen) {
        break;
      }
      if (millis() - lastPacketMs > 30000) {
        Update.abort();
        binHttp.end();
        setOtaStatus("error", 0.0f, 1.0f, 0.0f, "Download stream timeout", false, true);
        return;
      }
      delay(2);
    }
  }

  binHttp.end();

  if (totalLen > 0 && (int)writtenTotal != totalLen) {
    Update.abort();
    setOtaStatus("error", 0.0f, 1.0f, 0.0f, "Incomplete firmware download", false, true);
    return;
  }

  if (!Update.end(true) || !Update.isFinished()) {
    setOtaStatus("error", 0.0f, 1.0f, 0.0f, "Update.end failed", false, true);
    return;
  }

  setOtaStatus(
    "done",
    1.0f,
    1.0f,
    1.0f,
    "ESP32 updated to " + tagName + ". Rebooting...",
    false,
    true
  );
  delay(500);
  ESP.restart();
}

void otaTaskEntry(void* param) {
  (void)param;
  runGitHubOtaJob();
  vTaskDelete(nullptr);
}

void handleScan() {
  WiFi.mode(WIFI_AP_STA);
  WiFi.scanDelete();
  int n = WiFi.scanNetworks(false, true, false, 120);
  String json = "{\"ok\":true,\"networks\":[";
  if (n > 0) {
    for (int i = 0; i < n; i++) {
      if (i > 0) json += ",";
      String ssid = jsonEscape(WiFi.SSID(i));
      int rssi = WiFi.RSSI(i);
      bool secure = (WiFi.encryptionType(i) != WIFI_AUTH_OPEN);
      json += "{\"ssid\":\"" + ssid + "\",\"rssi\":" + String(rssi) + ",\"secure\":" + (secure ? "true" : "false") + "}";
    }
  }
  json += "]}";
  WiFi.scanDelete();
  server.send(200, "application/json", json);
}

void handleSetupPost() {
  if (!server.hasArg("ssid")) {
    server.send(400, "text/plain", "Missing ssid");
    return;
  }
  String ssid = server.arg("ssid");
  ssid.trim();
  if (ssid.length() == 0) {
    server.send(400, "text/plain", "Empty ssid");
    return;
  }
  String pass = server.hasArg("password") ? server.arg("password") : "";
  int pin = server.hasArg("pin") ? server.arg("pin").toInt() : 0;

  saveConfig(ssid, pass, pin);
  server.send(200, "text/plain", "OK");
  delay(400);
  ESP.restart();
}

void handleVersion() {
  server.send(200, "text/plain", FIRMWARE_VERSION);
}

void handleOtaCheck() {
  String tagName = "";
  String notes = "";
  String err = "";
  if (!fetchLatestGitHubRelease(tagName, notes, err)) {
    String json = "{\"update_available\":false,\"current_version\":\"" +
                  jsonEscape(String(FIRMWARE_VERSION)) +
                  "\",\"latest_version\":\"\",\"notes\":\"\",\"message\":\"" +
                  jsonEscape(err) + "\"}";
    server.send(200, "application/json", json);
    return;
  }

  bool avail = compareSemver(tagName, String(FIRMWARE_VERSION)) > 0;
  portENTER_CRITICAL(&otaMux);
  otaLatestVersion = tagName;
  otaUpdateAvailable = avail;
  portEXIT_CRITICAL(&otaMux);

  String msg = avail
    ? ("Update available: v" + String(FIRMWARE_VERSION) + " -> " + tagName)
    : ("No updates available (v" + String(FIRMWARE_VERSION) + ").");

  String json = "{\"update_available\":" + String(avail ? "true" : "false") +
                ",\"current_version\":\"" + jsonEscape(String(FIRMWARE_VERSION)) +
                "\",\"latest_version\":\"" + jsonEscape(tagName) +
                "\",\"notes\":\"" + jsonEscape(notes) +
                "\",\"message\":\"" + jsonEscape(msg) + "\"}";
  server.send(200, "application/json", json);
}

void handleOtaPull() {
  bool alreadyRunning = false;
  portENTER_CRITICAL(&otaMux);
  alreadyRunning = otaRunning;
  if (!alreadyRunning) {
    otaRunning = true;
    otaDone = false;
    otaProgress = 0.02f;
    otaDlProgress = 0.05f;
    otaFlashProgress = 0.0f;
    otaState = "checking";
    otaMessage = "Starting ESP32 OTA check...";
    otaStartMs = millis();
    otaTriggerPending = true;
  }
  portEXIT_CRITICAL(&otaMux);

  if (alreadyRunning) {
    server.send(202, "application/json", "{\"ok\":true,\"status\":\"already_running\"}");
    return;
  }

  server.send(202, "application/json", "{\"ok\":true,\"status\":\"started\"}");
}

void handleOtaStatus() {
  String st;
  String msg;
  float prog = 0.0f;
  float dlProg = 0.0f;
  float flashProg = 0.0f;
  bool running = false;
  bool done = false;
  unsigned long elapsedSec = 0;

  portENTER_CRITICAL(&otaMux);
  st = otaState;
  msg = otaMessage;
  prog = otaProgress;
  dlProg = otaDlProgress;
  flashProg = otaFlashProgress;
  running = otaRunning;
  done = otaDone;
  if (otaStartMs > 0) {
    elapsedSec = (millis() - otaStartMs) / 1000UL;
  }
  portEXIT_CRITICAL(&otaMux);

  String json = "{\"state\":\"" + jsonEscape(st) +
                "\",\"progress\":" + String(prog, 3) +
                ",\"dl_progress\":" + String(dlProg, 3) +
                ",\"flash_progress\":" + String(flashProg, 3) +
                ",\"running\":" + (running ? "true" : "false") +
                ",\"done\":" + (done ? "true" : "false") +
                ",\"elapsed_sec\":" + String(elapsedSec) +
                ",\"message\":\"" + jsonEscape(msg) + "\"}";
  server.send(200, "application/json", json);
}

void registerHttpRoutes() {
  server.on("/scan", HTTP_GET, handleScan);
  server.on("/setup", HTTP_POST, handleSetupPost);
  server.on("/version", HTTP_GET, handleVersion);
  server.on("/ota-check", HTTP_GET, handleOtaCheck);
  server.on("/ota-pull", HTTP_POST, handleOtaPull);
  server.on("/ota-status", HTTP_GET, handleOtaStatus);
}

void startApProvisioning() {
  apModeActive = true;
  WiFi.disconnect(true);
  WiFi.mode(WIFI_AP);
  WiFi.setSleep(false);
  WiFi.softAP(AP_SSID, AP_PASS);

  registerHttpRoutes();
  server.begin();
}

void startStationMode() {
  apModeActive = false;
  WiFi.mode(WIFI_STA);
  WiFi.setSleep(false);
  WiFi.begin(savedSsid.c_str(), savedPass.c_str());

  unsigned long t0 = millis();
  while (WiFi.status() != WL_CONNECTED && millis() - t0 < 15000UL) {
    delay(250);
  }

  if (WiFi.status() != WL_CONNECTED) {
    startApProvisioning();
    return;
  }

  if (MDNS.begin(MDNS_NAME)) {
    MDNS.addService("http", "tcp", 80);
    MDNS.addService("udp", "udp", UDP_PORT);
  }

  registerHttpRoutes();
  server.begin();

  udp.begin(UDP_PORT);
  lastUdpActivityMs = millis();
  udpTimedOut = false;
}

void checkUdpTimeout() {
  if (apModeActive) return;
  if (udpTimedOut) return;
  if (millis() - lastUdpActivityMs >= UDP_TIMEOUT_MS) {
    clearAllPinBuffers();
    FastLED.show();
    udpTimedOut = true;
  }
}

void processUdpPackets() {
  int pktSize = udp.parsePacket();
  if (pktSize <= 0) return;

  static uint8_t buf[32 + MAX_LEDS * 6 * 3];
  int len = udp.read(buf, sizeof(buf) - 1);
  if (len <= 0) return;
  buf[len] = '\0';

  if (len == 14 && memcmp(buf, "AMBILIGHT_PING", 14) == 0) {
    lastUdpActivityMs = millis();
    udpTimedOut = false;
    return;
  }

  if (len == 15 && memcmp(buf, "AMBILIGHT_RESET", 15) == 0) {
    clearConfigAndReboot();
    return;
  }

  // PIN_CFG:STD:<pin> -> set active pin strictly to incoming allowed pin
  if (len > 12 && memcmp(buf, "PIN_CFG:STD:", 12) == 0) {
    String pinStr = String((const char*)(buf + 12));
    pinStr.trim();
    int newPin = pinStr.toInt();
    if (isAllowedPin(newPin)) {
      clearAllPinBuffers();
      updateSavedPinOnly(newPin);
      FastLED.show();
    }
    lastUdpActivityMs = millis();
    udpTimedOut = false;
    return;
  }

  // Per-packet custom pin / multi-pin routing: 'A','u','r', chunkCount, then per chunk:
  // pin(1), startLo(1), startHi(1), countLo(1), countHi(1), rgbBytes(count*3)
  if (len >= 4 && buf[0] == 'A' && buf[1] == 'u' && buf[2] == 'r') {
    int chunkCount = buf[3];
    int pos = 4;
    clearAllPinBuffers();

    for (int c = 0; c < chunkCount; c++) {
      if (pos + 5 > len) break;
      uint8_t pin = buf[pos];
      int startIdx = (int)buf[pos + 1] | ((int)buf[pos + 2] << 8);
      int count = (int)buf[pos + 3] | ((int)buf[pos + 4] << 8);
      pos += 5;

      if (count < 0) break;
      long rgbBytesLong = (long)count * 3L;
      if (pos + rgbBytesLong > len) break;
      int rgbBytes = (int)rgbBytesLong;

      CRGB* targetBuf = bufferForPin((int)pin);
      if (targetBuf != nullptr) {
        for (int i = 0; i < count; i++) {
          int dstIdx = startIdx + i;
          int srcIdx = pos + i * 3;
          if (dstIdx >= 0 && dstIdx < MAX_LEDS) {
            targetBuf[dstIdx] = CRGB(buf[srcIdx], buf[srcIdx + 1], buf[srcIdx + 2]);
          }
        }
      }
      pos += rgbBytes;
    }

    lastUdpActivityMs = millis();
    udpTimedOut = false;
    FastLED.show();
    return;
  }

  // Legacy single-pin packet format: 'A','d','a', hi, lo, chk, rgbBytes
  if (len >= 9 && buf[0] == 'A' && buf[1] == 'd' && buf[2] == 'a') {
    uint8_t hi = buf[3];
    uint8_t lo = buf[4];
    uint8_t chk = buf[5];
    if ((hi ^ lo ^ 0x55) != chk) return;

    int count = ((int)hi << 8) + (int)lo + 1;
    if (count <= 0) return;
    if (count > MAX_LEDS) count = MAX_LEDS;

    int expectedBytes = 6 + count * 3;
    if (len < expectedBytes) return;

    lastUdpActivityMs = millis();
    udpTimedOut = false;

    clearAllPinBuffers();
    CRGB* targetBuf = bufferForPin(savedPin);
    if (targetBuf != nullptr) {
      for (int i = 0; i < count; i++) {
        int idx = 6 + i * 3;
        targetBuf[i] = CRGB(buf[idx], buf[idx + 1], buf[idx + 2]);
      }
    }
    FastLED.show();
  }
}

void setup() {
  pinMode(BOOT_BUTTON_PIN, INPUT_PULLUP);

  prefs.begin("ambilight", true);
  bool configured = prefs.getBool("configured", false);
  savedSsid = prefs.getString("ssid", "");
  savedPass = prefs.getString("pass", "");
  savedPin = prefs.getInt("pin", 0);
  prefs.end();

  if (!isAllowedPin(savedPin)) {
    savedPin = 0;
  }

  initAllLedStrips();
  lastUdpActivityMs = millis();
  udpTimedOut = false;

  if (!configured || savedSsid.length() == 0) {
    startApProvisioning();
  } else {
    startStationMode();
  }
}

void loop() {
  checkBootButtonReset();
  server.handleClient();

  bool launchTask = false;
  portENTER_CRITICAL(&otaMux);
  if (otaTriggerPending) {
    otaTriggerPending = false;
    launchTask = true;
  }
  portEXIT_CRITICAL(&otaMux);

  if (launchTask) {
    xTaskCreatePinnedToCore(
      otaTaskEntry,
      "GitHubOtaTask",
      8192,
      nullptr,
      1,
      nullptr,
      1
    );
  }

  bool isOtaActive = false;
  portENTER_CRITICAL(&otaMux);
  isOtaActive = otaRunning;
  portEXIT_CRITICAL(&otaMux);

  if (!apModeActive && !isOtaActive) {
    processUdpPackets();
    checkUdpTimeout();
  }
  delay(1);
}
