// Tests of the runner's portable core (runner/core): JSON, the connection
// store's rules, and the window's geometry. No test framework: each CHECK
// prints what failed, and the exit status counts failures. Builds anywhere
// with a C++17 compiler (README.md says how).

#include <array>
#include <cmath>
#include <cstdio>
#include <memory>
#include <optional>
#include <string>
#include <vector>

#include "core/connection_store.h"
#include "core/google_auth.h"
#include "core/json.h"
#include "core/caption.h"
#include "core/command_line.h"
#include "core/launcher_plan.h"
#include "core/links.h"
#include "core/media.h"
#include "core/org_identities.h"
#include "core/window_geometry.h"

using claktory::ConnectionStore;
using claktory::Json;
using claktory::Rect;
using claktory::SecretBlob;
using claktory::StoreFailure;

namespace {

int failures = 0;
int checks = 0;

#define CHECK(condition)                                               \
  do {                                                                 \
    ++checks;                                                          \
    if (!(condition)) {                                                \
      ++failures;                                                      \
      std::printf("FAILED %s:%d: %s\n", __FILE__, __LINE__, #condition); \
    }                                                                  \
  } while (0)

// ---- JSON ----

void JsonRoundTrips() {
  Json value = Json::MakeMap();
  value.Set("current", Json::String("factory://abc"));
  value.Set("saved", Json::MakeList({Json::String("a"), Json::String("b")}));
  Json keys = Json::MakeMap();
  keys.Set("factory://abc", Json::String("00ff"));
  value.Set("keys", keys);
  value.Set("n", Json::Int(-42));
  value.Set("x", Json::Double(2.0));
  value.Set("ok", Json::Bool(true));
  value.Set("none", Json());
  std::string text = claktory::WriteJson(value);
  std::optional<Json> back = claktory::ReadJson(text);
  CHECK(back.has_value());
  CHECK(back.has_value() && *back == value);
  // 2.0 stays a double.
  CHECK(back.has_value() && back->Find("x")->kind() == Json::Kind::kDouble);
  CHECK(back.has_value() && back->Find("n")->kind() == Json::Kind::kInt);
}

void JsonEscapes() {
  Json value = Json::String("quote \" backslash \\ tab \t nl \n \x01 é 🙂");
  std::string text = claktory::WriteJson(value);
  CHECK(text.find("\\u0001") != std::string::npos);
  std::optional<Json> back = claktory::ReadJson(text);
  CHECK(back.has_value() && *back == value);
  // \u escapes, a surrogate pair among them.
  std::optional<Json> read =
      claktory::ReadJson("\"\\u00e9\\ud83d\\ude42\\/\"");
  CHECK(read.has_value() && read->string_value() == "é🙂/");
  CHECK(!claktory::ReadJson("\"\\ud83d\"").has_value());
  CHECK(!claktory::ReadJson("\"\\ude42\"").has_value());
}

void JsonRefusesWhatIsntJson() {
  const char* bad[] = {"",       "{",         "{\"a\":}", "[1,]",  "01",
                       "1.",     "tru",       "{} x",     "\"\x01\"",
                       "{'a':1}", "[1 2]",    "nul",      "-"};
  for (const char* text : bad) {
    std::string error;
    bool refused = !claktory::ReadJson(text, &error).has_value();
    CHECK(refused);
    if (refused) CHECK(!error.empty());
  }
  // Too deep.
  std::string deep(100, '[');
  deep += std::string(100, ']');
  CHECK(!claktory::ReadJson(deep).has_value());
  // Whitespace around is fine.
  CHECK(claktory::ReadJson(" \n{ \"a\" : [ 1 , 2.5e3 , null ] }\t").has_value());
}

void JsonNumbers() {
  CHECK(claktory::ReadJson("9223372036854775807")->int_value() ==
        INT64_C(9223372036854775807));
  // Past 64 bits: a double.
  CHECK(claktory::ReadJson("92233720368547758070")->kind() ==
        Json::Kind::kDouble);
  CHECK(claktory::WriteJson(Json::Double(NAN)) == "null");
  CHECK(claktory::WriteJson(Json::Double(0.5)) == "0.5");
}

void JsonMapsCompareWithoutOrder() {
  CHECK(*claktory::ReadJson("{\"a\":1,\"b\":2}") ==
        *claktory::ReadJson("{\"b\":2,\"a\":1}"));
  CHECK(*claktory::ReadJson("{\"a\":1}") != *claktory::ReadJson("{\"a\":2}"));
  // A repeated key: the last wins, once.
  std::optional<Json> repeated = claktory::ReadJson("{\"a\":1,\"a\":2}");
  CHECK(repeated->map().size() == 1 && repeated->Find("a")->int_value() == 2);
}

// ---- The connection store ----

class MemoryBlob : public SecretBlob {
 public:
  ReadResult next;
  bool has = false;
  std::string data;
  std::optional<std::string> write_error;
  std::optional<std::string> erase_error;
  int writes = 0;

  ReadResult Read() override {
    if (next.status == ReadResult::Status::kUnavailable ||
        next.status == ReadResult::Status::kUnreadable) {
      return next;
    }
    ReadResult result;
    if (has) {
      result.status = ReadResult::Status::kFound;
      result.data = data;
    }
    return result;
  }
  std::optional<std::string> Write(const std::string& bytes) override {
    if (write_error) return write_error;
    ++writes;
    has = true;
    data = bytes;
    return std::nullopt;
  }
  std::optional<std::string> Erase() override {
    if (erase_error) return erase_error;
    has = false;
    data.clear();
    return std::nullopt;
  }
};

struct Store {
  MemoryBlob* blob;
  std::unique_ptr<ConnectionStore> store;
  std::string log;
};

Store MakeStore() {
  auto blob = std::make_unique<MemoryBlob>();
  Store made;
  made.blob = blob.get();
  made.store = std::make_unique<ConnectionStore>(
      std::move(blob), [](const std::string&) {});
  return made;
}

Json SomeConnections() {
  return *claktory::ReadJson(
      "{\"current\":\"factory://x\",\"saved\":[\"factory://x\"],"
      "\"keys\":{\"factory://x\":\"k\"},\"account\":{}}");
}

void StoreStartsEmpty() {
  Store s = MakeStore();
  auto read = s.store->Read();
  CHECK(std::holds_alternative<Json>(read));
  CHECK(std::get<Json>(read) == Json::MakeMap());
}

void StoreWritesNothingBeforeItsRead() {
  Store s = MakeStore();
  s.blob->has = true;
  s.blob->data = "kept";
  auto refused = s.store->Write(SomeConnections());
  CHECK(refused.has_value() && refused->code == "credentials_read_failed");
  CHECK(s.blob->writes == 0 && s.blob->data == "kept");
  CHECK(s.store->read_failed());
}

void StoreKeepsWhatItsGiven() {
  Store s = MakeStore();
  s.store->Read();
  CHECK(!s.store->Write(SomeConnections()).has_value());
  auto read = s.store->Read();
  CHECK(std::holds_alternative<Json>(read) &&
        std::get<Json>(read) == SomeConnections());
}

void StoreNeverWritesOverWhatItCouldntRead() {
  Store s = MakeStore();
  s.blob->has = true;
  s.blob->data = "kept";
  s.blob->next.status = SecretBlob::ReadResult::Status::kUnavailable;
  s.blob->next.error = "sharing violation";
  auto read = s.store->Read();
  CHECK(std::holds_alternative<StoreFailure>(read) &&
        std::get<StoreFailure>(read).code == "credentials_unavailable");
  auto refused = s.store->Write(SomeConnections());
  CHECK(refused.has_value() && refused->code == "credentials_read_failed");
  CHECK(s.blob->writes == 0 && s.blob->data == "kept");
  // A read that works again lets writes through.
  s.blob->next.status = SecretBlob::ReadResult::Status::kMissing;
  s.blob->data = "{}";
  CHECK(std::holds_alternative<Json>(s.store->Read()));
  CHECK(!s.store->Write(SomeConnections()).has_value());
}

void StoreSaysWhatsUnreadable() {
  Store s = MakeStore();
  s.blob->next.status = SecretBlob::ReadResult::Status::kUnreadable;
  s.blob->next.error = "The data is invalid.";
  auto read = s.store->Read();
  CHECK(std::holds_alternative<StoreFailure>(read) &&
        std::get<StoreFailure>(read).code == "credentials_unreadable");
  // Opened, but not connections: unreadable too, and nothing written over.
  Store t = MakeStore();
  t.blob->has = true;
  t.blob->data = "[1,2]";
  auto list = t.store->Read();
  CHECK(std::holds_alternative<StoreFailure>(list) &&
        std::get<StoreFailure>(list).code == "credentials_unreadable");
  CHECK(t.store->Write(SomeConnections())->code == "credentials_read_failed");
  CHECK(t.blob->data == "[1,2]");
  t.blob->data = "not json";
  CHECK(std::holds_alternative<StoreFailure>(t.store->Read()));
}

void StoreStartsOverAtThePersonsWord() {
  Store s = MakeStore();
  s.blob->has = true;
  s.blob->data = "garbage";
  CHECK(std::holds_alternative<StoreFailure>(s.store->Read()));
  CHECK(!s.store->Reset().has_value());
  CHECK(!s.blob->has);
  CHECK(!s.store->read_failed());
  CHECK(!s.store->Write(SomeConnections()).has_value());
  // A reset that fails says so, and still refuses writes.
  Store t = MakeStore();
  t.blob->has = true;
  t.blob->data = "garbage";
  t.store->Read();
  t.blob->erase_error = "access denied";
  auto reset = t.store->Reset();
  CHECK(reset.has_value() && reset->code == "credentials_reset_failed");
  CHECK(t.store->read_failed());
}

void StoreSaysWhenItCantWrite() {
  Store s = MakeStore();
  s.store->Read();
  s.blob->write_error = "disk full";
  auto failed = s.store->Write(SomeConnections());
  CHECK(failed.has_value() && failed->code == "credentials_write_failed" &&
        failed->message == "disk full");
  s.blob->write_error.reset();
  auto not_map = s.store->Write(Json::MakeList());
  CHECK(not_map.has_value() && not_map->code == "credentials_write_failed");
}

// ---- The window's geometry ----

void DefaultFrameIsCenteredAndCapped() {
  // A 1920 x 1040 work area at 100%: 78% x 85% is 1498 x 884, capped to
  // 1440 wide.
  Rect frame = claktory::DefaultFrame(Rect{0, 0, 1920, 1040}, 1.0);
  CHECK(frame.width() == 1440);
  CHECK(frame.height() == 884);
  CHECK(frame.left == 240 && frame.top == 78);
  // At 150% on a 4K screen the caps scale too.
  Rect big = claktory::DefaultFrame(Rect{0, 0, 3840, 2100}, 1.5);
  CHECK(big.width() == 2160 && big.height() == 1410);
  // A small screen still gets the smallest size.
  Rect small = claktory::DefaultFrame(Rect{100, 0, 900, 560}, 1.0);
  CHECK(small.width() == 800 && small.height() == 500);
  // On a second screen to the left.
  Rect left = claktory::DefaultFrame(Rect{-1920, 0, 0, 1040}, 1.0);
  CHECK(left.left == -1680);
}

void SavedFrameRoundTrips() {
  claktory::SavedFrame saved;
  saved.frame = Rect{-100, 20, 1300, 900};
  saved.maximized = true;
  auto back = claktory::SavedFrameFromJson(
      *claktory::ReadJson(claktory::WriteJson(claktory::SavedFrameToJson(saved))));
  CHECK(back.has_value() && back->frame == saved.frame && back->maximized);
  CHECK(!claktory::SavedFrameFromJson(*claktory::ReadJson("{\"left\":1}")));
  CHECK(!claktory::SavedFrameFromJson(*claktory::ReadJson(
      "{\"left\":10,\"top\":0,\"right\":5,\"bottom\":100}")));
  CHECK(!claktory::SavedFrameFromJson(*claktory::ReadJson("[]")));
}

void SavedFrameMustStillBeOnAScreen() {
  std::vector<Rect> screens = {Rect{0, 0, 1920, 1040}};
  CHECK(claktory::FrameStillFits(Rect{100, 100, 1300, 900}, screens, 1.0));
  // Its band off the top, or on a screen unplugged since.
  CHECK(!claktory::FrameStillFits(Rect{100, -400, 1300, 600}, screens, 1.0));
  CHECK(!claktory::FrameStillFits(Rect{2000, 100, 3200, 900}, screens, 1.0));
  // Mostly off the right edge, but enough of its band showing.
  CHECK(claktory::FrameStillFits(Rect{1700, 100, 2900, 900}, screens, 1.0));
  // Smaller than the smallest size.
  CHECK(!claktory::FrameStillFits(Rect{100, 100, 500, 400}, screens, 1.0));
  // A second screen holds it.
  screens.push_back(Rect{1920, 0, 3840, 1080});
  CHECK(claktory::FrameStillFits(Rect{2000, 100, 3200, 900}, screens, 1.0));
}

// ---- The title bar drawn into the window ----

void CaptionButtonsWinOverTheTopEdge() {
  using claktory::CaptionHit;
  using claktory::HitInClient;
  // A 1000 px wide client area, an 8 px top edge, and the buttons at the
  // top right, 46 x 32 each.
  claktory::CaptionButtons buttons{Rect{862, 0, 908, 32}, Rect{908, 0, 954, 32},
                                   Rect{954, 0, 1000, 32}};
  CHECK(HitInClient(930, 2, 1000, 8, buttons) == CaptionHit::kMaximize);
  CHECK(HitInClient(999, 0, 1000, 8, buttons) == CaptionHit::kClose);
  CHECK(HitInClient(862, 31, 1000, 8, buttons) == CaptionHit::kMinimize);
  // Just past them, the app's own.
  CHECK(HitInClient(861, 20, 1000, 8, buttons) == CaptionHit::kClient);
  CHECK(HitInClient(930, 32, 1000, 8, buttons) == CaptionHit::kClient);
  // Elsewhere along the top, the edge resizes, its corners diagonally.
  CHECK(HitInClient(400, 7, 1000, 8, buttons) == CaptionHit::kTop);
  CHECK(HitInClient(3, 3, 1000, 8, buttons) == CaptionHit::kTopLeft);
  CHECK(HitInClient(400, 8, 1000, 8, buttons) == CaptionHit::kClient);
  // Maximized there's no edge; before the app says where its buttons are,
  // there are none.
  CHECK(HitInClient(400, 0, 1000, 0, buttons) == CaptionHit::kClient);
  CHECK(HitInClient(930, 2, 1000, 8, std::nullopt) == CaptionHit::kTop);
  CHECK(HitInClient(995, 2, 1000, 8, std::nullopt) == CaptionHit::kTopRight);
}

void ACaptionButtonActsOnlyReleasedWhereItWentDown() {
  using claktory::CaptionButton;
  claktory::CaptionPointer pointer;
  CHECK(pointer.Move(CaptionButton::kMaximize));
  CHECK(!pointer.Move(CaptionButton::kMaximize));
  CHECK(pointer.Press(CaptionButton::kMaximize));
  CHECK(pointer.Release(CaptionButton::kMaximize) == CaptionButton::kMaximize);
  CHECK(!pointer.pressed().has_value());
  // Pressed on Close, released on Minimize: nothing.
  pointer.Press(CaptionButton::kClose);
  CHECK(!pointer.Release(CaptionButton::kMinimize).has_value());
  CHECK(pointer.hovered() == CaptionButton::kMinimize);
  // Pressed, then the pointer left the window: nothing, and nothing shows.
  pointer.Press(CaptionButton::kClose);
  CHECK(pointer.Leave());
  CHECK(!pointer.hovered().has_value() && !pointer.pressed().has_value());
  CHECK(!pointer.Release(CaptionButton::kClose).has_value());
  CHECK(pointer.Leave());
  CHECK(!pointer.Leave());
}

// ---- the launcher's rules ----

void LauncherVersionsAreDigitsAndDots() {
  CHECK(claktory::IsAppVersion("0.1.27"));
  CHECK(claktory::IsAppVersion("1"));
  CHECK(claktory::IsAppVersion("2026.11.19.1958"));
  CHECK(!claktory::IsAppVersion(""));
  CHECK(!claktory::IsAppVersion("."));
  CHECK(!claktory::IsAppVersion(".1"));
  CHECK(!claktory::IsAppVersion("1."));
  CHECK(!claktory::IsAppVersion("1..2"));
  CHECK(!claktory::IsAppVersion(".."));
  CHECK(!claktory::IsAppVersion("..\\..\\x"));
  CHECK(!claktory::IsAppVersion("C:\\x"));
  CHECK(!claktory::IsAppVersion("0.1.27\\..\\0.1.26"));
  CHECK(!claktory::IsAppVersion("0.1.27 "));
  CHECK(!claktory::IsAppVersion("v0.1.27"));
  CHECK(!claktory::IsAppVersion(std::string(33, '1')));
  CHECK(claktory::IsAppVersion(std::string(32, '1')));
}

void LauncherReadsOnlyAVersionFromItsPointer() {
  CHECK(claktory::PointedVersion("0.1.27") == "0.1.27");
  CHECK(claktory::PointedVersion("0.1.27\r\n") == "0.1.27");
  CHECK(claktory::PointedVersion("  0.1.27\n\n") == "0.1.27");
  CHECK(claktory::PointedVersion("").empty());
  CHECK(claktory::PointedVersion("\n").empty());
  CHECK(claktory::PointedVersion("0.1.27\n0.1.26").empty());
  CHECK(claktory::PointedVersion("..").empty());
  CHECK(claktory::PointedVersion(std::string("0.1\0.27", 7)).empty());
  // A byte-order mark is no part of a version.
  CHECK(claktory::PointedVersion("\xEF\xBB\xBF" "0.1.27").empty());
}

void LauncherCountsOnlyAFailedExitAsFailing() {
  CHECK(!claktory::FailedToStart(false, 0));
  CHECK(!claktory::FailedToStart(false, 1));
  // Handed over to the app already running.
  CHECK(!claktory::FailedToStart(true, 0));
  CHECK(claktory::FailedToStart(true, 1));
  CHECK(claktory::FailedToStart(true, 0xC0000005ul));
}

void LauncherTakesTheProcessToWaitFor() {
  std::wstring arguments = L"--after 4321 claktory://open";
  CHECK(claktory::TakeAfter(&arguments) == 4321);
  CHECK(arguments == L"claktory://open");
  arguments = L"--after 4321";
  CHECK(claktory::TakeAfter(&arguments) == 4321);
  CHECK(arguments.empty());
  for (const wchar_t* kept :
       {L"", L"claktory://open --after 4321", L"--after", L"--after x",
        L"--after 0", L"--after 12x", L"--after 4294967296",
        L"--after 99999999999", L"--afterward 12"}) {
    arguments = kept;
    CHECK(claktory::TakeAfter(&arguments) == 0);
    CHECK(arguments == kept);
  }
  arguments = L"--after 4294967295";
  CHECK(claktory::TakeAfter(&arguments) == 4294967295ul);
}

void TheAppFindsItsLauncherTwoFoldersUp() {
  CHECK(claktory::LauncherFor(
            L"C:\\Users\\ann\\AppData\\Local\\Programs\\Claktory\\app\\0.1.27\\Claktory.exe") ==
        L"C:\\Users\\ann\\AppData\\Local\\Programs\\Claktory\\Claktory.exe");
  CHECK(claktory::LauncherFor(L"D:\\Claktory\\APP\\0.1.27\\Claktory.exe") ==
        L"D:\\Claktory\\Claktory.exe");
  for (const wchar_t* elsewhere :
       {L"C:\\build\\app\\build\\windows\\x64\\runner\\Release\\Claktory.exe",
        L"C:\\Claktory\\app\\v0.1.27\\Claktory.exe",
        L"C:\\Claktory\\app\\0.1.27.partial\\Claktory.exe",
        L"C:\\Claktory\\apps\\0.1.27\\Claktory.exe",
        L"app\\0.1.27\\Claktory.exe", L"Claktory.exe", L""}) {
    CHECK(claktory::LauncherFor(elsewhere).empty());
  }
}

void CommandLinesQuoteAsWindowsReadsThem() {
  CHECK(claktory::CommandLine(L"C:\\Claktory\\factoryd.exe",
                              {L"install", L"--check"}) ==
        L"\"C:\\Claktory\\factoryd.exe\" install --check");
  CHECK(claktory::CommandLine(L"C:\\Program Files\\f.exe", {}) ==
        L"\"C:\\Program Files\\f.exe\"");
  CHECK(claktory::CommandLine(L"f.exe", {L""}) == L"\"f.exe\" \"\"");
  CHECK(claktory::CommandLine(L"f.exe", {L"a b"}) == L"\"f.exe\" \"a b\"");
  CHECK(claktory::CommandLine(L"f.exe", {L"say \"hi\""}) ==
        L"\"f.exe\" \"say \\\"hi\\\"\"");
  // Backslashes are literal unless a quote follows them.
  CHECK(claktory::CommandLine(L"f.exe", {L"C:\\a\\b"}) ==
        L"\"f.exe\" C:\\a\\b");
  CHECK(claktory::CommandLine(L"f.exe", {L"C:\\my dir\\"}) ==
        L"\"f.exe\" \"C:\\my dir\\\\\"");
  CHECK(claktory::CommandLine(L"f.exe", {L"a\\\"b"}) ==
        L"\"f.exe\" \"a\\\\\\\"b\"");
  CHECK(claktory::CommandLine(L"f.exe", {L"tab\there"}) ==
        L"\"f.exe\" \"tab\there\"");
}

void LauncherDeletesOnlyVersionsNeitherPointerNames() {
  auto stale = claktory::StaleVersions(
      {"0.1.25", "0.1.26", "0.1.27", "launcher.log", "..", "x", "0.1.28.tmp"},
      "0.1.27", "0.1.26");
  CHECK(stale.size() == 1 && stale[0] == "0.1.25");
  // With no previous, only current is kept.
  stale = claktory::StaleVersions({"0.1.26", "0.1.27"}, "0.1.27", "");
  CHECK(stale.size() == 1 && stale[0] == "0.1.26");
  // With no current, the launcher deletes nothing (it isn't called), but
  // the rule itself still never names a non-version.
  stale = claktory::StaleVersions({"current", "previous"}, "", "");
  CHECK(stale.empty());
}

void OnlyTheAppsLinksAreTaken() {
  CHECK(claktory::IsAppLink("claktory://add?code=factory%3A%2F%2F%3Ft%3Dab"));
  CHECK(claktory::IsAppLink("claktory-dev://add?code=x"));
  CHECK(claktory::IsAppLink("claktory-debug://add?code=x"));
  CHECK(claktory::IsAppLink("factory://?t=ab&e=cd"));
  // Windows hands the scheme over as it was typed.
  CHECK(claktory::IsAppLink("Claktory://add?code=x"));
  // Toast starts, paths, other schemes and look-alikes aren't links.
  CHECK(!claktory::IsAppLink("-Embedding"));
  CHECK(!claktory::IsAppLink("C:\\Users\\a\\claktory.txt"));
  CHECK(!claktory::IsAppLink("https://claktory.com/pair#t=ab"));
  CHECK(!claktory::IsAppLink("claktoryx://add"));
  CHECK(!claktory::IsAppLink("claktory"));
  CHECK(!claktory::IsAppLink(""));
  // A space, a control character or a byte past ASCII: not as a browser
  // hands a link over.
  CHECK(!claktory::IsAppLink("claktory://add?code=a b"));
  CHECK(!claktory::IsAppLink("claktory://add?code=a\nb"));
  CHECK(!claktory::IsAppLink("claktory://add?code=\xc3\xa9"));
  // As long as the app takes, and no longer.
  std::string longest = "claktory://add?code=";
  longest.append(claktory::kLinkMaxLength - longest.size(), 'a');
  CHECK(claktory::IsAppLink(longest));
  CHECK(!claktory::IsAppLink(longest + "a"));
  auto links = claktory::AppLinks(
      {"-Embedding", "claktory://add?code=1", "x", "factory://?t=2"});
  CHECK(links.size() == 2 && links[0] == "claktory://add?code=1" &&
        links[1] == "factory://?t=2");
}

void AStartFromALinkCarriesNothingElse() {
  // `claktory:x" --after "123`, handed to the open command unencoded.
  std::vector<std::string> injected = {"claktory:x", "--after", "123"};
  auto links = claktory::AppLinks(injected);
  CHECK(links.size() == 1 && links[0] == "claktory:x");
  CHECK(claktory::NonLinkArguments(injected).empty());
  // Without a link, the arguments are the app's.
  auto own = claktory::NonLinkArguments({"--after", "123", "-Embedding"});
  CHECK(own.size() == 3 && own[0] == "--after" && own[2] == "-Embedding");
}

// ---- Videos opened in another app ----

void OnlyALocalVideoIsOpenedElsewhere() {
  using claktory::IsVideoToOpen;
  CHECK(IsVideoToOpen("C:\\Users\\me\\clips\\river.mp4"));
  CHECK(IsVideoToOpen("D:/work/River Trip.MOV"));
  CHECK(IsVideoToOpen("c:\\a\\b.final.m4v"));
  // Anything that could run a program, or isn't a file on this PC.
  CHECK(!IsVideoToOpen("C:\\Users\\me\\setup.exe"));
  CHECK(!IsVideoToOpen("C:\\Users\\me\\river.mp4.exe"));
  CHECK(!IsVideoToOpen("C:\\Users\\me\\river.mp4\\..\\run.bat"));
  CHECK(!IsVideoToOpen("C:\\Users\\me\\notes.exe:clip.mp4"));
  CHECK(!IsVideoToOpen("\\\\server\\share\\river.mp4"));
  CHECK(!IsVideoToOpen("\\\\?\\C:\\river.mp4"));
  CHECK(!IsVideoToOpen("river.mp4"));
  CHECK(!IsVideoToOpen("C:river.mp4"));
  CHECK(!IsVideoToOpen("/home/me/river.mp4"));
  CHECK(!IsVideoToOpen("C:\\clips\\river.mp4 "));
  CHECK(!IsVideoToOpen("C:\\clips\\river.mp4."));
  CHECK(!IsVideoToOpen("C:\\clips\\river\n.mp4"));
  CHECK(!IsVideoToOpen("C:\\clips.mp4\\river"));
  CHECK(!IsVideoToOpen("C:\\clips\\.mp4\\"));
  CHECK(!IsVideoToOpen(""));
}

// ---- Sign in with Google ----

std::string Hex(const std::array<uint8_t, 32>& digest) {
  static const char kDigits[] = "0123456789abcdef";
  std::string out;
  for (uint8_t byte : digest) {
    out.push_back(kDigits[byte >> 4]);
    out.push_back(kDigits[byte & 15]);
  }
  return out;
}

void Sha256MatchesItsStandard() {
  using claktory::Sha256;
  CHECK(Hex(Sha256("")) ==
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
  CHECK(Hex(Sha256("abc")) ==
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
  CHECK(Hex(Sha256("abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")) ==
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");
  CHECK(Hex(Sha256(std::string(1000, 'a'))) ==
        "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3");
}

// RFC 7636's example: these bytes, their verifier and its S256 challenge.
const std::vector<uint8_t> kRfcVerifierBytes = {
    116, 24,  223, 180, 151, 153, 224, 37,  79,  250, 96,
    125, 216, 173, 187, 186, 22,  212, 37,  77,  105, 214,
    191, 240, 91,  88,  5,   88,  83,  132, 141, 121};
const std::vector<uint8_t> kStateBytes(32, 7);

std::optional<claktory::GoogleAuthRequest> TestRequest(
    const std::string& authorize = claktory::kGoogleAuthorize,
    const std::string& token = claktory::kGoogleToken, bool test_build = false,
    const std::string& secret = "") {
  return claktory::GoogleAuthRequest::Make(
      "123-abc.apps.googleusercontent.com", authorize, token, "bm9uY2U",
      "me@acme.com", secret, kRfcVerifierBytes, kStateBytes, 5555, test_build);
}

void GoogleSignInGoesOnlyToGoogleInARelease() {
  using claktory::GoogleAuthRequest;
  CHECK(TestRequest().has_value());
  CHECK(!TestRequest("https://accounts.google.com.evil.example/auth").has_value());
  CHECK(!TestRequest(claktory::kGoogleAuthorize, "https://evil.example/token")
             .has_value());
  // A test build also reaches a stand-in issuer on this PC, or any https
  // page; never plain http elsewhere, or a page with a user name in it.
  CHECK(!TestRequest("http://127.0.0.1:19050/authorize",
                     "http://127.0.0.1:19050/token")
             .has_value());
  CHECK(TestRequest("http://127.0.0.1:19050/authorize",
                    "http://127.0.0.1:19050/token", true)
            .has_value());
  CHECK(!TestRequest("http://qa.example/authorize", "http://qa.example/token",
                     true)
             .has_value());
  CHECK(!TestRequest("https://google.com@evil.example/auth",
                     "https://evil.example/token", true)
             .has_value());
  // No random bytes to be had: no sign-in, rather than a guessable one.
  CHECK(!GoogleAuthRequest::Make("id", claktory::kGoogleAuthorize,
                                 claktory::kGoogleToken, "bm9uY2U", "", "", {},
                                 kStateBytes, 5555, false)
             .has_value());
  CHECK(!GoogleAuthRequest::Make("id", claktory::kGoogleAuthorize,
                                 claktory::kGoogleToken, "bm9uY2U", "", "",
                                 kRfcVerifierBytes, std::vector<uint8_t>(31),
                                 5555, false)
             .has_value());
  CHECK(!GoogleAuthRequest::Make("id&scope=all", claktory::kGoogleAuthorize,
                                 claktory::kGoogleToken, "bm9uY2U", "", "",
                                 kRfcVerifierBytes, kStateBytes, 5555, false)
             .has_value());
  CHECK(!GoogleAuthRequest::Make("id", claktory::kGoogleAuthorize,
                                 claktory::kGoogleToken, "", "", "",
                                 kRfcVerifierBytes, kStateBytes, 5555, false)
             .has_value());
  CHECK(!GoogleAuthRequest::Make("id", claktory::kGoogleAuthorize,
                                 claktory::kGoogleToken, "bm9uY2U", "", "",
                                 kRfcVerifierBytes, kStateBytes, 0, false)
             .has_value());
}

void GoogleSignInAsksForTheLeast() {
  std::optional<claktory::GoogleAuthRequest> request = TestRequest();
  CHECK(request.has_value());
  if (!request) return;
  CHECK(request->verifier == "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
  CHECK(request->Challenge() == "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
  CHECK(request->redirect == "http://127.0.0.1:5555/oauth2redirect");
  std::string url = request->Url();
  CHECK(url.rfind(std::string(claktory::kGoogleAuthorize) + "?", 0) == 0);
  CHECK(url.find("&scope=openid%20email&") != std::string::npos);
  CHECK(url.find("&prompt=select_account") != std::string::npos);
  CHECK(url.find("&code_challenge_method=S256&") != std::string::npos);
  CHECK(url.find(
            "&redirect_uri=http%3A%2F%2F127.0.0.1%3A5555%2Foauth2redirect&") !=
        std::string::npos);
  CHECK(url.find("&login_hint=me%40acme.com") != std::string::npos);
  CHECK(url.find("&state=" + request->state + "&") != std::string::npos);
  CHECK(url.find("access_type") == std::string::npos);
  CHECK(url.find(request->verifier) == std::string::npos);
  std::string body = request->ExchangeBody("4/a b");
  CHECK(body ==
        "code=4%2Fa%20b&client_id=123-abc.apps.googleusercontent.com"
        "&redirect_uri=http%3A%2F%2F127.0.0.1%3A5555%2Foauth2redirect"
        "&grant_type=authorization_code"
        "&code_verifier=dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
  std::optional<claktory::GoogleAuthRequest> with_secret =
      TestRequest(claktory::kGoogleAuthorize, claktory::kGoogleToken, false,
                  "GOCSPX-public");
  CHECK(with_secret.has_value() &&
        with_secret->ExchangeBody("c").find("&client_secret=GOCSPX-public&") !=
            std::string::npos);
}

void OnlyThisSignInsAnswerEndsTheWait() {
  using Kind = claktory::GoogleCallback::Kind;
  using claktory::ReadGoogleCallback;
  std::optional<claktory::GoogleAuthRequest> request = TestRequest();
  if (!request) return;
  const std::string state = request->state;
  auto head = [](const std::string& line) {
    return line + "\r\nHost: 127.0.0.1:5555\r\n\r\n";
  };
  auto kind = [&](const std::string& line) {
    return ReadGoogleCallback(*request, head(line)).kind;
  };
  // Strays: answered 400, and the wait goes on.
  CHECK(kind("GET /favicon.ico HTTP/1.1") == Kind::kStray);
  CHECK(kind("GET /oauth2redirect?code=x&state=other HTTP/1.1") == Kind::kStray);
  CHECK(kind("GET /oauth2redirect?code=x HTTP/1.1") == Kind::kStray);
  CHECK(kind("GET /?code=x&state=" + state + " HTTP/1.1") == Kind::kStray);
  CHECK(kind("POST /oauth2redirect?code=x&state=" + state + " HTTP/1.1") ==
        Kind::kStray);
  CHECK(kind("GET /oauth2redirect?code=x&state=" + state + "&state=" + state +
             " HTTP/1.1") == Kind::kStray);
  CHECK(kind("GET /oauth2redirect?code=x&state=" + state + "%zz HTTP/1.1") ==
        Kind::kStray);
  CHECK(kind("garbage") == Kind::kStray);
  CHECK(kind("") == Kind::kStray);
  // This sign-in's answers.
  claktory::GoogleCallback code = ReadGoogleCallback(
      *request, head("GET /oauth2redirect?state=" + state +
                     "&code=4%2F0Ab&scope=email HTTP/1.1"));
  CHECK(code.kind == Kind::kCode && code.value == "4/0Ab");
  CHECK(kind("GET /oauth2redirect?error=access_denied&state=" + state +
             " HTTP/1.1") == Kind::kDeclined);
  claktory::GoogleCallback failed = ReadGoogleCallback(
      *request, head("GET /oauth2redirect?error=%3Cb%3Eserver_error&state=" +
                     state + " HTTP/1.1"));
  CHECK(failed.kind == Kind::kFailed &&
        failed.value == "Google said bserver_error.");
  CHECK(kind("GET /oauth2redirect?state=" + state + "&code= HTTP/1.1") ==
        Kind::kFailed);
  // The page says only that.
  std::string page = claktory::GoogleAnswerPage();
  CHECK(page.rfind("HTTP/1.1 200 OK\r\n", 0) == 0);
  CHECK(page.find("You can go back to Claktory.") != std::string::npos);
  CHECK(page.find("Location") == std::string::npos);
  CHECK(claktory::GoogleStrayPage().rfind("HTTP/1.1 400 ", 0) == 0);
}

void OnlyTheIdTokenComesBack() {
  using claktory::ReadGoogleTokenAnswer;
  claktory::GoogleTokenAnswer ok = ReadGoogleTokenAnswer(
      200, R"({"access_token":"ya29","id_token":"eyJ.x.y","expires_in":3599})");
  CHECK(ok.ok && ok.value == "eyJ.x.y");
  claktory::GoogleTokenAnswer refused = ReadGoogleTokenAnswer(
      400, R"({"error":"invalid_grant","error_description":"Bad Request"})");
  CHECK(!refused.ok && refused.value == "Google refused the sign-in: Bad Request");
  claktory::GoogleTokenAnswer odd = ReadGoogleTokenAnswer(502, "<html>");
  CHECK(!odd.ok && odd.value == "Google's sign-in answered 502.");
  claktory::GoogleTokenAnswer none =
      ReadGoogleTokenAnswer(200, R"({"access_token":"ya29"})");
  CHECK(!none.ok && none.value.find("ya29") == std::string::npos);
}

void OrgIdentitiesArePlainFileNames() {
  using claktory::IsOrgIdentityName;
  CHECK(IsOrgIdentityName("index"));
  CHECK(IsOrgIdentityName("org-0123456789abcdef0123456789ab"));
  CHECK(!IsOrgIdentityName(""));
  CHECK(!IsOrgIdentityName("org-0123456789abcdef0123456789abc"));
  CHECK(!IsOrgIdentityName("..\\connections"));
  CHECK(!IsOrgIdentityName("org.dpapi"));
  CHECK(!IsOrgIdentityName("Index"));
  CHECK(!IsOrgIdentityName("con:x"));
  CHECK(claktory::OrgIdentityEntropy("index") !=
        claktory::OrgIdentityEntropy("org-1"));
}

}  // namespace

int main() {
  JsonRoundTrips();
  JsonEscapes();
  JsonRefusesWhatIsntJson();
  JsonNumbers();
  JsonMapsCompareWithoutOrder();
  StoreStartsEmpty();
  StoreWritesNothingBeforeItsRead();
  StoreKeepsWhatItsGiven();
  StoreNeverWritesOverWhatItCouldntRead();
  StoreSaysWhatsUnreadable();
  StoreStartsOverAtThePersonsWord();
  StoreSaysWhenItCantWrite();
  DefaultFrameIsCenteredAndCapped();
  SavedFrameRoundTrips();
  SavedFrameMustStillBeOnAScreen();
  CaptionButtonsWinOverTheTopEdge();
  ACaptionButtonActsOnlyReleasedWhereItWentDown();
  LauncherVersionsAreDigitsAndDots();
  LauncherReadsOnlyAVersionFromItsPointer();
  LauncherCountsOnlyAFailedExitAsFailing();
  LauncherTakesTheProcessToWaitFor();
  TheAppFindsItsLauncherTwoFoldersUp();
  CommandLinesQuoteAsWindowsReadsThem();
  LauncherDeletesOnlyVersionsNeitherPointerNames();
  OnlyTheAppsLinksAreTaken();
  AStartFromALinkCarriesNothingElse();
  OnlyALocalVideoIsOpenedElsewhere();
  Sha256MatchesItsStandard();
  GoogleSignInGoesOnlyToGoogleInARelease();
  GoogleSignInAsksForTheLeast();
  OnlyThisSignInsAnswerEndsTheWait();
  OnlyTheIdTokenComesBack();
  OrgIdentitiesArePlainFileNames();
  std::printf("%d checks, %d failed\n", checks, failures);
  return failures == 0 ? 0 : 1;
}
