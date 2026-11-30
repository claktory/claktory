#include "core/google_auth.h"

#include <cstring>

#include "core/json.h"

namespace claktory {

const char kGoogleAuthorize[] = "https://accounts.google.com/o/oauth2/v2/auth";
const char kGoogleRedirectPath[] = "/oauth2redirect";
const char kGoogleToken[] = "https://oauth2.googleapis.com/token";

namespace {

constexpr size_t kRandomBytes = 32;

uint32_t Rotate(uint32_t value, int bits) {
  return (value >> bits) | (value << (32 - bits));
}

constexpr uint32_t kRounds[64] = {
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1,
    0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3,
    0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
    0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147,
    0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
    0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
    0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
    0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
    0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2};

void Compress(uint32_t state[8], const uint8_t block[64]) {
  uint32_t w[64];
  for (int i = 0; i < 16; ++i) {
    w[i] = (uint32_t{block[i * 4]} << 24) | (uint32_t{block[i * 4 + 1]} << 16) |
           (uint32_t{block[i * 4 + 2]} << 8) | uint32_t{block[i * 4 + 3]};
  }
  for (int i = 16; i < 64; ++i) {
    uint32_t s0 = Rotate(w[i - 15], 7) ^ Rotate(w[i - 15], 18) ^ (w[i - 15] >> 3);
    uint32_t s1 = Rotate(w[i - 2], 17) ^ Rotate(w[i - 2], 19) ^ (w[i - 2] >> 10);
    w[i] = w[i - 16] + s0 + w[i - 7] + s1;
  }
  uint32_t a = state[0], b = state[1], c = state[2], d = state[3];
  uint32_t e = state[4], f = state[5], g = state[6], h = state[7];
  for (int i = 0; i < 64; ++i) {
    uint32_t s1 = Rotate(e, 6) ^ Rotate(e, 11) ^ Rotate(e, 25);
    uint32_t choose = (e & f) ^ (~e & g);
    uint32_t t1 = h + s1 + choose + kRounds[i] + w[i];
    uint32_t s0 = Rotate(a, 2) ^ Rotate(a, 13) ^ Rotate(a, 22);
    uint32_t majority = (a & b) ^ (a & c) ^ (b & c);
    uint32_t t2 = s0 + majority;
    h = g;
    g = f;
    f = e;
    e = d + t1;
    d = c;
    c = b;
    b = a;
    a = t1 + t2;
  }
  state[0] += a;
  state[1] += b;
  state[2] += c;
  state[3] += d;
  state[4] += e;
  state[5] += f;
  state[6] += g;
  state[7] += h;
}

bool Unreserved(char c) {
  return (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') ||
         (c >= '0' && c <= '9') || c == '-' || c == '.' || c == '_' ||
         c == '~';
}

bool Only(const std::string& value, size_t least, size_t most,
          bool (*allowed)(char)) {
  if (value.size() < least || value.size() > most) return false;
  for (char c : value) {
    if (!allowed(c)) return false;
  }
  return true;
}

bool ClientIdCharacter(char c) {
  return (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') ||
         (c >= '0' && c <= '9') || c == '-' || c == '.' || c == '_';
}

bool Base64UrlCharacter(char c) {
  return (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') ||
         (c >= '0' && c <= '9') || c == '-' || c == '_';
}

bool Printable(char c) {
  auto byte = static_cast<unsigned char>(c);
  return byte >= 0x20 && byte != 0x7f;
}

// A URL's scheme and host, lowercase; nullopt when it has a user name or
// password, no host, or anything that isn't printable.
struct Place {
  std::string scheme;
  std::string host;
};

std::string Lower(std::string value) {
  for (char& c : value) {
    if (c >= 'A' && c <= 'Z') c = static_cast<char>(c - 'A' + 'a');
  }
  return value;
}

std::optional<Place> PlaceOf(const std::string& url) {
  for (char c : url) {
    if (!Printable(c) || c == ' ') return std::nullopt;
  }
  size_t colon = url.find("://");
  if (colon == std::string::npos || colon == 0) return std::nullopt;
  size_t start = colon + 3;
  size_t end = url.find_first_of("/?#", start);
  std::string authority =
      url.substr(start, end == std::string::npos ? std::string::npos
                                                 : end - start);
  if (authority.empty() || authority.find('@') != std::string::npos) {
    return std::nullopt;
  }
  size_t port = authority.find(':');
  std::string host = authority.substr(0, port);
  if (host.empty()) return std::nullopt;
  if (port != std::string::npos) {
    std::string digits = authority.substr(port + 1);
    if (digits.empty() || digits.size() > 5) return std::nullopt;
    for (char c : digits) {
      if (c < '0' || c > '9') return std::nullopt;
    }
  }
  return Place{Lower(url.substr(0, colon)), Lower(host)};
}

bool Reachable(const std::string& url) {
  std::optional<Place> place = PlaceOf(url);
  if (!place) return false;
  if (place->scheme == "https") return true;
  return place->scheme == "http" &&
         (place->host == "127.0.0.1" || place->host == "localhost");
}

int HexValue(char c) {
  if (c >= '0' && c <= '9') return c - '0';
  if (c >= 'a' && c <= 'f') return c - 'a' + 10;
  if (c >= 'A' && c <= 'F') return c - 'A' + 10;
  return -1;
}

// A query's value, %XX and + undone; nullopt when it's malformed.
std::optional<std::string> QueryDecode(const std::string& value) {
  std::string out;
  for (size_t i = 0; i < value.size(); ++i) {
    char c = value[i];
    if (c == '+') {
      out.push_back(' ');
    } else if (c == '%') {
      if (i + 2 >= value.size()) return std::nullopt;
      int high = HexValue(value[i + 1]);
      int low = HexValue(value[i + 2]);
      if (high < 0 || low < 0) return std::nullopt;
      out.push_back(static_cast<char>(high * 16 + low));
      i += 2;
    } else {
      out.push_back(c);
    }
  }
  return out;
}

// What Google said went wrong, as a word it uses ("access_denied"), never
// anything else a page could put there.
std::string ErrorWord(const std::string& error) {
  std::string word;
  for (char c : error) {
    if (word.size() == 64) break;
    if ((c >= 'a' && c <= 'z') || c == '_') word.push_back(c);
  }
  return word.empty() ? "no" : word;
}

GoogleCallback Failed(std::string why) {
  return GoogleCallback{GoogleCallback::Kind::kFailed, std::move(why)};
}

GoogleCallback Stray() { return GoogleCallback{}; }

// Whether [a] and [b] are equal, in a time that doesn't depend on where they
// differ.
bool SameText(const std::string& a, const std::string& b) {
  if (a.size() != b.size()) return false;
  unsigned char difference = 0;
  for (size_t i = 0; i < a.size(); ++i) {
    difference = static_cast<unsigned char>(difference | (a[i] ^ b[i]));
  }
  return difference == 0;
}

}  // namespace

std::array<uint8_t, 32> Sha256(const std::string& data) {
  uint32_t state[8] = {0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                       0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19};
  std::vector<uint8_t> message(data.begin(), data.end());
  uint64_t bits = static_cast<uint64_t>(data.size()) * 8;
  message.push_back(0x80);
  while (message.size() % 64 != 56) message.push_back(0);
  for (int i = 7; i >= 0; --i) {
    message.push_back(static_cast<uint8_t>(bits >> (i * 8)));
  }
  for (size_t at = 0; at < message.size(); at += 64) {
    Compress(state, &message[at]);
  }
  std::array<uint8_t, 32> digest{};
  for (int i = 0; i < 8; ++i) {
    digest[i * 4] = static_cast<uint8_t>(state[i] >> 24);
    digest[i * 4 + 1] = static_cast<uint8_t>(state[i] >> 16);
    digest[i * 4 + 2] = static_cast<uint8_t>(state[i] >> 8);
    digest[i * 4 + 3] = static_cast<uint8_t>(state[i]);
  }
  return digest;
}

std::string Base64Url(const uint8_t* data, size_t size) {
  static const char kAlphabet[] =
      "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
  std::string out;
  size_t i = 0;
  for (; i + 3 <= size; i += 3) {
    uint32_t n = (uint32_t{data[i]} << 16) | (uint32_t{data[i + 1]} << 8) |
                 uint32_t{data[i + 2]};
    out.push_back(kAlphabet[(n >> 18) & 63]);
    out.push_back(kAlphabet[(n >> 12) & 63]);
    out.push_back(kAlphabet[(n >> 6) & 63]);
    out.push_back(kAlphabet[n & 63]);
  }
  if (size - i == 1) {
    uint32_t n = uint32_t{data[i]} << 16;
    out.push_back(kAlphabet[(n >> 18) & 63]);
    out.push_back(kAlphabet[(n >> 12) & 63]);
  } else if (size - i == 2) {
    uint32_t n = (uint32_t{data[i]} << 16) | (uint32_t{data[i + 1]} << 8);
    out.push_back(kAlphabet[(n >> 18) & 63]);
    out.push_back(kAlphabet[(n >> 12) & 63]);
    out.push_back(kAlphabet[(n >> 6) & 63]);
  }
  return out;
}

std::string PercentEncode(const std::string& value) {
  static const char kHex[] = "0123456789ABCDEF";
  std::string out;
  for (char c : value) {
    if (Unreserved(c)) {
      out.push_back(c);
    } else {
      auto byte = static_cast<unsigned char>(c);
      out.push_back('%');
      out.push_back(kHex[byte >> 4]);
      out.push_back(kHex[byte & 15]);
    }
  }
  return out;
}

bool GoogleEndpointsAllowed(const std::string& authorize,
                            const std::string& token, bool test_build) {
  if (!test_build) return authorize == kGoogleAuthorize && token == kGoogleToken;
  return Reachable(authorize) && Reachable(token);
}

std::optional<GoogleAuthRequest> GoogleAuthRequest::Make(
    const std::string& client_id, const std::string& authorize,
    const std::string& token, const std::string& nonce,
    const std::string& login_hint, const std::string& client_secret,
    const std::vector<uint8_t>& verifier_bytes,
    const std::vector<uint8_t>& state_bytes, uint16_t port, bool test_build) {
  if (!Only(client_id, 1, 255, ClientIdCharacter) ||
      !Only(nonce, 1, 128, Base64UrlCharacter) ||
      !Only(login_hint, 0, 320, Printable) ||
      !Only(client_secret, 0, 255, ClientIdCharacter) ||
      verifier_bytes.size() != kRandomBytes ||
      state_bytes.size() != kRandomBytes || port == 0 ||
      !GoogleEndpointsAllowed(authorize, token, test_build)) {
    return std::nullopt;
  }
  GoogleAuthRequest request;
  request.client_id = client_id;
  request.authorize = authorize;
  request.token = token;
  request.nonce = nonce;
  request.login_hint = login_hint;
  request.client_secret = client_secret;
  request.verifier = Base64Url(verifier_bytes.data(), verifier_bytes.size());
  request.state = Base64Url(state_bytes.data(), state_bytes.size());
  request.redirect =
      "http://127.0.0.1:" + std::to_string(port) + kGoogleRedirectPath;
  return request;
}

std::string GoogleAuthRequest::Challenge() const {
  std::array<uint8_t, 32> digest = Sha256(verifier);
  return Base64Url(digest.data(), digest.size());
}

std::string GoogleAuthRequest::Url() const {
  std::string url = authorize;
  url.push_back(authorize.find('?') == std::string::npos ? '?' : '&');
  const std::pair<const char*, std::string> fields[] = {
      {"client_id", client_id},
      {"redirect_uri", redirect},
      {"response_type", "code"},
      {"scope", "openid email"},
      {"code_challenge", Challenge()},
      {"code_challenge_method", "S256"},
      {"state", state},
      {"nonce", nonce},
      {"prompt", "select_account"},
  };
  bool first = true;
  for (const auto& [name, value] : fields) {
    if (!first) url.push_back('&');
    first = false;
    url += name;
    url.push_back('=');
    url += PercentEncode(value);
  }
  if (!login_hint.empty()) url += "&login_hint=" + PercentEncode(login_hint);
  return url;
}

std::string GoogleAuthRequest::ExchangeBody(const std::string& code) const {
  return "code=" + PercentEncode(code) +
         "&client_id=" + PercentEncode(client_id) +
         (client_secret.empty()
              ? std::string()
              : "&client_secret=" + PercentEncode(client_secret)) +
         "&redirect_uri=" + PercentEncode(redirect) +
         "&grant_type=authorization_code&code_verifier=" +
         PercentEncode(verifier);
}

GoogleCallback ReadGoogleCallback(const GoogleAuthRequest& request,
                                  const std::string& head) {
  size_t line_end = head.find("\r\n");
  std::string line = head.substr(0, line_end);
  size_t first = line.find(' ');
  size_t last = line.rfind(' ');
  if (first == std::string::npos || last == first ||
      line.substr(0, first) != "GET" ||
      line.compare(last + 1, 7, "HTTP/1.") != 0) {
    return Stray();
  }
  std::string target = line.substr(first + 1, last - first - 1);
  size_t mark = target.find('?');
  if (mark == std::string::npos || target.substr(0, mark) != kGoogleRedirectPath) {
    return Stray();
  }
  std::optional<std::string> state, code, error;
  std::string query = target.substr(mark + 1);
  size_t at = 0;
  while (at <= query.size()) {
    size_t end = query.find('&', at);
    if (end == std::string::npos) end = query.size();
    std::string pair = query.substr(at, end - at);
    at = end + 1;
    if (pair.empty()) continue;
    size_t equals = pair.find('=');
    std::optional<std::string> name = QueryDecode(pair.substr(0, equals));
    std::optional<std::string> value = QueryDecode(
        equals == std::string::npos ? std::string() : pair.substr(equals + 1));
    if (!name || !value) return Stray();
    std::optional<std::string>* slot = *name == "state"  ? &state
                                       : *name == "code" ? &code
                                       : *name == "error" ? &error
                                                          : nullptr;
    if (slot == nullptr) continue;
    // Said twice, it's no answer of Google's.
    if (slot->has_value()) return Stray();
    *slot = *value;
  }
  if (!state || !SameText(*state, request.state)) return Stray();
  if (error) {
    if (*error == "access_denied") {
      return GoogleCallback{GoogleCallback::Kind::kDeclined, std::string()};
    }
    return Failed("Google said " + ErrorWord(*error) + ".");
  }
  if (!code || code->empty()) return Failed("Google's answer had no code.");
  return GoogleCallback{GoogleCallback::Kind::kCode, *code};
}

std::string GoogleAnswerPage() {
  const std::string body =
      "<!doctype html><meta charset=\"utf-8\"><title>Claktory</title>"
      "<p>You can go back to Claktory.</p>";
  return "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n"
         "Content-Length: " +
         std::to_string(body.size()) +
         "\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n"
         "Connection: close\r\n\r\n" +
         body;
}

std::string GoogleStrayPage() {
  return "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n"
         "Cache-Control: no-store\r\nConnection: close\r\n\r\n";
}

GoogleTokenAnswer ReadGoogleTokenAnswer(int status, const std::string& body) {
  std::optional<Json> json = ReadJson(body);
  if (status == 200 && json) {
    const Json* token = json->Find("id_token");
    if (token != nullptr && token->is_string() &&
        !token->string_value().empty()) {
      return GoogleTokenAnswer{true, token->string_value()};
    }
  }
  const Json* said = json ? json->Find("error_description") : nullptr;
  if (said == nullptr || !said->is_string()) {
    said = json ? json->Find("error") : nullptr;
  }
  if (said != nullptr && said->is_string() && !said->string_value().empty()) {
    std::string words;
    for (char c : said->string_value()) {
      if (words.size() == 200) break;
      if (Printable(c)) words.push_back(c);
    }
    return GoogleTokenAnswer{false, "Google refused the sign-in: " + words};
  }
  return GoogleTokenAnswer{
      false, "Google's sign-in answered " + std::to_string(status) + "."};
}

}  // namespace claktory
