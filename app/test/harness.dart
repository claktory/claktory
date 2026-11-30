import 'dart:async' show Completer, unawaited;

import 'package:factory_app/mobile/drawer.dart'
    show PhoneDrawerHost, PhoneDrawerHostState;
import 'package:factory_app/mobile/panel_page.dart' show panelRoute;
import 'package:factory_app/mobile/platform_policy.dart'
    show PhonePlatformPolicy;
import 'package:factory_app/app_update.dart';
import 'package:factory_app/app_views/transport.dart' show AppSurfaceData;
import 'package:factory_app/backend.dart';
import 'package:factory_app/focus_layout.dart' show focusLayoutOf;
import 'package:factory_app/paced.dart'
    show PreviewBox, ReadFirst, ReadOnward, ReadProgress;
import 'package:factory_app/connections.dart';
import 'package:factory_app/device_account.dart' show DeviceAccount;
import 'package:factory_app/diagnostics_record.dart'
    show ViewerKey, ViewerKind, recordDetail;
import 'package:factory_app/drafts.dart';
import 'package:factory_app/history.dart';
import 'package:factory_app/layout.dart'
    show chatOnly, isChatOnly, layoutOf, leaves;
import 'package:factory_app/panes.dart'
    show extensionPane, panelsArePanes, withExtension;
import 'package:factory_app/login.dart';
import 'package:factory_app/loopback_forward.dart';
import 'package:factory_app/protocol/factory/v1/factory.pb.dart';
import 'package:factory_app/scanner.dart';
import 'package:factory_app/scope.dart';
import 'package:factory_app/settings_view.dart'
    show SettingsView, settingsSectionsOf;
import 'package:factory_app/shell.dart';
import 'package:factory_app/state.dart';
import 'package:factory_app/update.dart';
import 'package:factory_app/voice_session.dart' show VoiceBarHost;
import 'package:factory_app/windows_caption.dart' show CaptionButtons;
import 'package:factory_app/zoom.dart';
import 'package:fixnum/fixnum.dart';
import 'package:flutter/foundation.dart' show ValueListenable;
import 'package:flutter/gestures.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

/// A backend that records requests instead of sending them, and accepts them
/// all unless [refuse] is set.
class RecordingBackend extends Backend {
  RecordingBackend({super.localBackend})
    : super(
        workspace: WorkspaceStore(),
        transcript: TranscriptStore(),
        explorer: ExplorerStore(),
        extensionView: ExtensionViewStore(),
      ) {
    connected.value = true;
  }

  final sent = <ClientMessage>[];

  /// When set, every request fails with this reason.
  String? refuse;

  /// How many times the person asked to reconnect (a tap on Reconnecting…,
  /// Reconnect): counted, not done, since nothing runs here.
  var reconnectsAsked = 0;

  @override
  void reconnectNow() => reconnectsAsked++;

  /// What viewers told diagnostics: each event's kind and detail.
  final viewerNotes = <String>[];

  @override
  void noteViewer(
    ViewerKind kind,
    Map<ViewerKey, Object> detail, [
    Duration took = Duration.zero,
  ]) => viewerNotes.add('${kind.name} ${recordDetail(detail)}');

  /// Runs when a request is sent, before it's answered: what the backend
  /// would broadcast because of it.
  void Function(ClientMessage message)? onSend;

  /// What Claktory answers a request with when it holds it for Undo
  /// (AnswerHeld), as SetAnswerHold asks; null: it goes at once.
  AnswerHeld? Function(ClientMessage message)? heldAs;

  /// When set, UndoAnswer is refused with this code and words.
  (ErrorCode, String)? undoRefused;

  Future<void> _record(ClientMessage message) {
    sent.add(message);
    onSend?.call(message);
    final reason = refuse;
    if (reason != null) return Future.error(RequestFailure(reason));
    if (heldAs?.call(message) case final held?) noteHeld(message, held);
    return Future.value();
  }

  @override
  Future<void> sendAnswerHold(Duration hold) => _record(
    ClientMessage(setAnswerHold: SetAnswerHold(holdMs: hold.inMilliseconds)),
  );

  @override
  Future<void> sendUndoAnswer(String id) async {
    await _record(ClientMessage(undoAnswer: UndoAnswer(id: id)));
    if (undoRefused case (final code, final words)) {
      throw RequestFailure(words, code: code);
    }
  }

  @override
  Future<void> deleteSealedCopy(String path, String sha256) => _record(
    ClientMessage(
      deleteSealedCopy: DeleteSealedCopy(path: path, sha256: sha256),
    ),
  );

  @override
  Future<void> sendMacBrowser(ClientMessage message) => _record(message);

  @override
  Future<void> createProject(String name) =>
      _record(ClientMessage(createProject: CreateProject(name: name)));

  /// What [getTeamChecklist] answers a request with; null refuses it, as
  /// for an agent that leads no one.
  TeamChecklist? Function(GetTeamChecklist request)? teamChecklist;

  @override
  Future<TeamChecklist> getTeamChecklist(
    String agentId, {
    String band = '',
    int offset = 0,
    int limit = 0,
    String group = '',
  }) async {
    final request = GetTeamChecklist(
      agentId: agentId,
      band: band,
      offset: offset,
      limit: limit,
      group: group,
    );
    await _record(ClientMessage(getTeamChecklist: request));
    final answer = teamChecklist?.call(request);
    if (answer == null) {
      throw const RequestFailure('It leads no one.');
    }
    return answer;
  }

  /// Recorded, and this device's record changed as the backend would.
  @override
  Future<void> setChecklistScope(String agentId, {required bool team}) async {
    await _record(
      ClientMessage(
        setChecklistScope: SetChecklistScope(agentId: agentId, team: team),
      ),
    );
    final record = presentation.value.deepCopy();
    record.checklistTeam.remove(agentId);
    if (team) record.checklistTeam.add(agentId);
    presentation.value = record;
  }

  /// What [listErrandLog] answers: the browser log.
  ErrandLog errandLog = ErrandLog();

  @override
  Future<ErrandLog> listErrandLog({String agentId = ''}) async {
    await _record(
      ClientMessage(listErrandLog: ListErrandLog(agentId: agentId)),
    );
    return errandLog;
  }

  @override
  Future<void> updateProject(UpdateProject update) =>
      _record(ClientMessage(updateProject: update));

  @override
  Future<void> deleteProject(String projectId) => _record(
    ClientMessage(deleteProject: DeleteProject(projectId: projectId)),
  );

  @override
  Future<void> createAgent(CreateAgent agent) =>
      _record(ClientMessage(createAgent: agent));

  @override
  Future<void> updateAgent(UpdateAgent update) =>
      _record(ClientMessage(updateAgent: update));

  @override
  Future<void> deleteAgent(String agentId) =>
      _record(ClientMessage(deleteAgent: DeleteAgent(agentId: agentId)));

  @override
  Future<void> selectAgent(String agentId) =>
      _record(ClientMessage(selectAgent: SelectAgent(agentId: agentId)));

  @override
  Future<void> setFocusMode(bool on) =>
      _record(ClientMessage(setFocusMode: SetFocusMode(on: on)));

  @override
  Future<void> watchTranscript(WatchTranscript? target) =>
      _record(ClientMessage(watchTranscript: target ?? WatchTranscript()));

  @override
  Future<void> paneOpened(String agentId, String paneId) => _record(
    ClientMessage(
      paneOpened: PaneOpened(agentId: agentId, paneId: paneId),
    ),
  );

  @override
  Future<void> sendMessage(
    String agentId,
    String text, {
    String clientId = '',
    List<Attachment> attachments = const [],
    bool voice = false,
    int checklistItem = 0,
    String checklistAgentId = '',
  }) => _record(
    ClientMessage(
      sendMessage: SendMessage(
        agentId: agentId,
        text: text,
        clientId: clientId,
        attachments: attachments,
        voice: voice,
        checklistItem: checklistItem,
        checklistAgentId: checklistAgentId,
      ),
    ),
  );

  @override
  Future<void> installSpeechModel() =>
      _record(ClientMessage(installSpeechModel: InstallSpeechModel()));

  @override
  Future<void> removeSpeechModel() =>
      _record(ClientMessage(removeSpeechModel: RemoveSpeechModel()));

  @override
  Future<void> retryVoiceMessage(String agentId, Int64 messageId) => _record(
    ClientMessage(
      retryVoiceMessage: RetryVoiceMessage(
        agentId: agentId,
        messageId: messageId,
      ),
    ),
  );

  @override
  Future<void> discardVoiceMessage(String agentId, Int64 messageId) => _record(
    ClientMessage(
      discardVoiceMessage: DiscardVoiceMessage(
        agentId: agentId,
        messageId: messageId,
      ),
    ),
  );

  /// Uploads are taken whole at once, each put in the agent's uploads as
  /// it's named.
  @override
  Future<int> startUpload(
    String uploadId,
    String agentId, {
    required String name,
    required int size,
    String mime = '',
  }) async {
    await _record(
      ClientMessage(
        startUpload: StartUpload(
          uploadId: uploadId,
          agentId: agentId,
          name: name,
          size: Int64(size),
          mime: mime,
        ),
      ),
    );
    _uploads[uploadId] = (agentId, name, size, mime);
    return 0;
  }

  final _uploads = <String, (String, String, int, String)>{};

  @override
  Future<int> uploadChunk(String uploadId, int offset, List<int> data) async =>
      offset + data.length;

  @override
  Future<Attachment> finishUpload(String uploadId, {String sha256 = ''}) async {
    await _record(
      ClientMessage(
        finishUpload: FinishUpload(uploadId: uploadId, sha256: sha256),
      ),
    );
    final (agentId, name, size, mime) = _uploads.remove(uploadId)!;
    return Attachment(
      path: '/uploads/$agentId/$name',
      name: name,
      size: Int64(size),
      mime: mime,
    );
  }

  @override
  Future<void> cancelUpload(String uploadId) {
    _uploads.remove(uploadId);
    return _record(
      ClientMessage(cancelUpload: CancelUpload(uploadId: uploadId)),
    );
  }

  @override
  Future<void> stopAgent(String agentId) =>
      _record(ClientMessage(stopAgent: StopAgent(agentId: agentId)));

  @override
  Future<void> tryAgainNow(String agentId) =>
      _record(ClientMessage(tryAgainNow: TryAgainNow(agentId: agentId)));

  @override
  Future<void> continueOnAlternative(
    String agentId, {
    bool allWaiting = false,
    int expectedOthers = 0,
  }) => _record(
    ClientMessage(
      continueOnAlternative: ContinueOnAlternative(
        agentId: agentId,
        allWaiting: allWaiting,
        expectedOthers: expectedOthers,
      ),
    ),
  );

  @override
  Future<void> setChatModel(String chatId, String model) => _record(
    ClientMessage(
      setChatModel: SetChatModel(chatId: chatId, model: model),
    ),
  );

  @override
  Future<void> setUsageAutoContinue(bool on) => _record(
    ClientMessage(setUsageAutoContinue: SetUsageAutoContinue(on: on)),
  );

  @override
  Future<void> switchBack(
    String agentId, {
    bool all = false,
    int expectedOthers = 0,
  }) => _record(
    ClientMessage(
      switchBack: SwitchBack(
        agentId: agentId,
        all: all,
        expectedOthers: expectedOthers,
      ),
    ),
  );

  @override
  Future<void> decideProposal(
    String agentId,
    String proposalId, {
    required bool approve,
    String comment = '',
    String chatId = '',
    bool reply = false,
    int? revision,
  }) => _record(
    ClientMessage(
      decideProposal: DecideProposal(
        agentId: agentId,
        chatId: chatId,
        proposalId: proposalId,
        approve: approve && !reply,
        comment: comment,
        reply: reply,
        revision: revision == null || revision <= 0 ? null : revision,
      ),
    ),
  );

  @override
  Future<void> stopTask(String agentId, String taskId) => _record(
    ClientMessage(
      stopTask: StopTask(agentId: agentId, taskId: taskId),
    ),
  );

  @override
  Future<void> changeMonitor(
    String agentId,
    int monitorId,
    MonitorAction action,
  ) => _record(
    ClientMessage(
      changeMonitor: ChangeMonitor(
        agentId: agentId,
        monitorId: monitorId,
        action: action,
      ),
    ),
  );

  @override
  Future<void> forkConversation(String agentId, Int64 seq, Int64 timestampMs) =>
      _record(
        ClientMessage(
          forkConversation: ForkConversation(
            agentId: agentId,
            seq: seq,
            timestampMs: timestampMs,
          ),
        ),
      );

  /// What [listBranches] answers: an agent's other versions, by its id.
  final branches = <String, List<Branch>>{};

  @override
  Future<Branches> listBranches(String agentId) async {
    await _record(ClientMessage(listBranches: ListBranches(agentId: agentId)));
    return Branches(agentId: agentId, branches: branches[agentId] ?? const []);
  }

  @override
  Future<void> switchBranch(String agentId, String branchId) => _record(
    ClientMessage(
      switchBranch: SwitchBranch(agentId: agentId, branchId: branchId),
    ),
  );

  @override
  Future<void> deleteBranch(String agentId, String branchId) => _record(
    ClientMessage(
      deleteBranch: DeleteBranch(agentId: agentId, branchId: branchId),
    ),
  );

  /// The pieces of release archives asked for: (version, offset).
  final fetched = <(String, int)>[];

  @override
  Future<AppPiece> fetchApp(
    String version,
    int offset, {
    int maxBytes = 0,
  }) async {
    fetched.add((version, offset));
    final reason = refuse;
    if (reason != null) throw RequestFailure(reason);
    return AppPiece(
      size: 3,
      sha256: 'ab',
      appName: 'Factory.app',
      data: [1, 2, 3],
    );
  }

  /// What [listFolders] answers, by the path asked; any other path doesn't
  /// exist.
  final folderLists = <String, FolderList>{};

  /// Where a new project would go, as [previewProjectFolder] answers:
  /// the workspace's folder and the name made into an id, as factoryd's.
  String Function(String name) projectFolder = (name) => name.trim().isEmpty
      ? ''
      : '/Users/me/.factory/workspace/'
            '${name.trim().toLowerCase().replaceAll(RegExp('[^a-z0-9]+'), '-')}';

  @override
  Future<ProjectFolderPreview> previewProjectFolder(String name) async {
    await _record(
      ClientMessage(previewProjectFolder: PreviewProjectFolder(name: name)),
    );
    return ProjectFolderPreview(name: name, path: projectFolder(name));
  }

  @override
  Future<FolderList> listFolders(String path) async {
    await _record(ClientMessage(listFolders: ListFolders(path: path)));
    final list = folderLists[path];
    if (list == null) {
      throw RequestFailure("Can't read $path: it doesn't exist");
    }
    return list;
  }

  /// What [readFile] answers, by path; any other path can't be read.
  final files = <String, FileContent>{};

  /// How long this link takes for so many bytes (#379); as the real
  /// backend measures it when unset (nothing, here).
  Duration Function(int bytes)? linkTime;

  @override
  Duration? readTime(int bytes) =>
      linkTime?.call(bytes) ?? super.readTime(bytes);

  /// Awaited before [readFile] answers (to keep a file coming, say).
  Future<void> Function(ReadFile request)? holdRead;

  /// The files whose reads stopped after their first piece, as told
  /// ([Backend.readFile]'s onFirst).
  final stoppedAtFirst = <String>[];

  /// What [readFile] answers when asked for a preview, by path (#379);
  /// [files]' when there's none.
  final previews = <String, FileContent>{};

  /// What [readFile] answers when asked for a sound file as this device
  /// plays it (ReadFile.playable), by path: a copy made for it;
  /// [files]' when there's none.
  final playables = <String, FileContent>{};

  /// What [readStill] answers, by path: a video's first frame. A path
  /// with none is answered as a Claktory from before stills: the file's
  /// first 64 bytes.
  final stills = <String, FileContent>{};

  @override
  Future<FileContent> readStill(
    String path, {
    String computerId = '',
    required PreviewBox preview,
  }) async {
    final still = stills[path];
    if (still == null) {
      return _readFile(
        path,
        computerId: computerId,
        maxBytes: 64,
        offset: 0,
        expectedSha256: '',
        preview: preview,
        still: true,
      );
    }
    await _record(
      ClientMessage(
        readFile: ReadFile(
          path: path,
          computerId: computerId.isEmpty ? null : computerId,
          maxBytes: Int64(64),
          previewWidth: preview.width,
          previewHeight: preview.height,
          still: true,
        ),
      ),
    );
    return still;
  }

  /// The versions kept when files were sealed, by "path@sha256": what
  /// [readFile] answers for ReadFile.sealed_sha256.
  final sealedVersions = <String, FileContent>{};

  /// Whether [readFile] reads from an offset, as backends since videos do.
  var rangedReads = true;

  /// Each file's ink layers (ListInkLayers): none unless a test adds some.
  final inkLayers = <String, List<InkLayer>>{};

  /// Ink blobs by their SHA-256 (ReadInkBlob).
  final inkBlobs = <String, List<int>>{};

  @override
  Future<InkLayerList> listInkLayers(String path) async {
    await _record(ClientMessage(listInkLayers: ListInkLayers(path: path)));
    return InkLayerList(path: path, layers: inkLayers[path] ?? const []);
  }

  @override
  Future<InkBlobData> readInkBlob(String sha256, {int offset = 0}) async {
    await _record(
      ClientMessage(
        readInkBlob: ReadInkBlob(sha256: sha256, offset: Int64(offset)),
      ),
    );
    final bytes = inkBlobs[sha256];
    if (bytes == null) return InkBlobData(sha256: sha256, error: 'unknown');
    return InkBlobData(
      sha256: sha256,
      offset: Int64(offset),
      size: Int64(bytes.length),
      data: bytes.sublist(offset),
    );
  }

  @override
  Future<FileContent> readFile(
    String path, {
    String computerId = '',
    int maxBytes = 0,
    int offset = 0,
    String expectedSha256 = '',
    ReadProgress? onProgress,
    ReadOnward? carryOn,
    ReadFirst? onFirst,
    PreviewBox? preview,
    int previewPage = 0,
    String sealedSha256 = '',
    String unlessSha256 = '',
    bool playable = false,
    bool waveform = false,
  }) async {
    final read = await _readFile(
      path,
      computerId: computerId,
      maxBytes: maxBytes,
      offset: offset,
      expectedSha256: expectedSha256,
      preview: preview,
      previewPage: previewPage,
      sealedSha256: sealedSha256,
      unlessSha256: unlessSha256,
      playable: playable,
      waveform: waveform,
    );
    if (read.unchanged) return read;
    // Told to stop after its first piece (a link too slow, #379): only
    // that piece, as the backend's paced read would answer.
    const piece = 64 * 1024;
    // Told whether to go on past the first piece, and not to: that piece.
    if (onFirst != null &&
        read.error.isEmpty &&
        read.data.length > piece &&
        !onFirst(read)) {
      stoppedAtFirst.add(path);
      onProgress?.call(offset + piece, read.size.toInt());
      return read.deepCopy()
        ..data = read.data.sublist(0, piece)
        ..truncated = true;
    }
    if (carryOn != null &&
        read.error.isEmpty &&
        read.data.length > piece &&
        !carryOn(offset + piece, read.size.toInt())) {
      onProgress?.call(offset + piece, read.size.toInt());
      return read.deepCopy()
        ..data = read.data.sublist(0, piece)
        ..truncated = true;
    }
    // In one piece here.
    if (read.error.isEmpty) {
      onProgress?.call(offset + read.data.length, read.size.toInt());
    }
    return read;
  }

  Future<FileContent> _readFile(
    String path, {
    String computerId = '',
    required int maxBytes,
    required int offset,
    required String expectedSha256,
    PreviewBox? preview,
    int previewPage = 0,
    String sealedSha256 = '',
    String unlessSha256 = '',
    bool playable = false,
    bool waveform = false,
    bool still = false,
  }) async {
    final request = ReadFile(
      path: path,
      computerId: computerId.isEmpty ? null : computerId,
      maxBytes: Int64(maxBytes),
      offset: Int64(offset),
      expectedSha256: expectedSha256,
      previewWidth: preview?.width,
      previewHeight: preview?.height,
      previewPage: previewPage == 0 ? null : previewPage,
      sealedSha256: sealedSha256.isEmpty ? null : sealedSha256,
      unlessSha256: unlessSha256.isEmpty ? null : unlessSha256,
      playable: playable ? true : null,
      waveform: waveform ? true : null,
      still: still ? true : null,
    );
    await _record(ClientMessage(readFile: request));
    await holdRead?.call(request);
    // A sealed version: the copy kept of it, never a preview.
    final sealed = sealedSha256.isEmpty
        ? null
        : sealedVersions['$path@$sealedSha256'] ??
              FileContent(
                path: path,
                error: "This sealed version wasn't kept.",
              );
    // Asked for a preview, and the backend has one (#379): it, as the
    // file.
    final found =
        sealed ??
        (preview == null ? null : previews[path]) ??
        (playable ? playables[path] : null) ??
        files[path];
    // Its loudness and length only when asked for.
    final file = waveform || found == null
        ? found
        : (found.deepCopy()
            ..clearWaveform()
            ..clearDurationMs());
    if (file == null) {
      return FileContent(path: path, error: 'No such file: $path');
    }
    // Another version now than the one being read (ReadFile.expected_sha256).
    if (expectedSha256.isNotEmpty && expectedSha256 != file.sha256) {
      return FileContent(path: path, error: 'changed');
    }
    // Still the version this device keeps (ReadFile.unless_sha256): no
    // bytes, unless this is a Claktory from before it.
    if (sealed == null &&
        knowsUnless &&
        unlessSha256.isNotEmpty &&
        unlessSha256 == file.sha256) {
      final original = files[path] ?? file;
      return FileContent(
        path: path,
        mime: original.mime,
        size: original.size,
        modifiedMs: original.modifiedMs,
        sha256: original.sha256,
        seals: original.hasSeals() ? original.seals : null,
        unchanged: true,
      );
    }
    if (offset == 0 && maxBytes == 0) return file;
    // A backend from before ranged reads answers from the start.
    if (!rangedReads) offset = 0;
    // A range of it, as the backend reads a video.
    final end = maxBytes == 0
        ? file.data.length
        : (offset + maxBytes).clamp(0, file.data.length);
    final truncated = offset > 0 || end < file.data.length;
    final read = file.deepCopy()
      ..data = file.data.sublist(offset.clamp(0, file.data.length), end)
      ..offset = Int64(offset)
      ..truncated = truncated;
    // As the backend reads an image, or any file but a video or a PDF: a
    // part from its start has no hash unless one was asked for.
    final ranged =
        offset > 0 ||
        file.mime.startsWith('video/') ||
        file.mime == 'application/pdf';
    if (partsUnhashed && truncated && !ranged && expectedSha256.isEmpty) {
      read.sha256 = '';
    }
    return read;
  }

  /// Whether it answers ReadFile.unless_sha256; false, a Claktory from
  /// before it, which reads the file as asked.
  var knowsUnless = true;

  /// Answers a part of an image read from its start without its hash, as
  /// the backend does (only ranges of videos and PDFs, and every range
  /// past the start, carry the whole file's).
  var partsUnhashed = false;

  /// Whether [setLayout] changes the agent's layout, as the backend would
  /// (Settings and other pages open as panes); else it's only recorded.
  var appliesLayouts = false;

  @override
  Future<void> setLayout(
    String agentId,
    ViewNode? root, {
    String? focus,
  }) async {
    await _record(
      ClientMessage(
        setLayout: SetLayout(agentId: agentId, root: root, focus: focus),
      ),
    );
    if (!appliesLayouts) return;
    // As the backend does: the agent's layout is it now, and its expanded
    // pane the one asked for, or kept while it's still there.
    final now = workspace.workspace.deepCopy();
    for (final agent in now.agents) {
      if (agent.id != agentId) continue;
      if (root == null) {
        agent.clearLayout();
      } else {
        agent.layout = root;
      }
      // Older apps read the first panel pane as its open panel.
      agent.openPanel =
          leaves(root ?? chatOnly())
              .where((leaf) => leaf.leaf.kind == 'extension')
              .firstOrNull
              ?.leaf
              .path ??
          '';
      final expanded = focus ?? agent.layoutFocus;
      agent.layoutFocus =
          root != null && leaves(root).any((leaf) => leaf.id == expanded)
          ? expanded
          : '';
    }
    workspace.apply(now);
  }

  /// What [searchConversation] answers for each request; nothing found
  /// when unset.
  ConversationMatches Function(SearchConversation request)? matches;

  @override
  Future<ConversationMatches> searchConversation({
    String agentId = '',
    String chatId = '',
    String pipeId = '',
    required String query,
    int? beforeSeq,
    int limit = 100,
  }) async {
    final request = SearchConversation(
      agentId: agentId,
      chatId: chatId,
      pipeId: pipeId,
      query: query,
      beforeSeq: beforeSeq == null ? null : Int64(beforeSeq),
      limit: limit,
    );
    await _record(ClientMessage(searchConversation: request));
    return matches?.call(request) ??
        ConversationMatches(query: query, agentId: agentId, chatId: chatId);
  }

  /// The entries before the transcript's first, which [loadFrom] pages in
  /// (from the seq asked for); none when empty.
  var earlierEntries = <Entry>[];

  @override
  Future<void> loadFrom(String agentId, int seq) async {
    if (transcript.length == 0) return;
    final first = transcript[0].seq;
    await _record(
      ClientMessage(
        loadEntries: LoadEntries(
          agentId: agentId,
          beforeSeq: Int64(first),
          fromSeq: Int64(seq),
        ),
      ),
    );
    final page = [
      for (final entry in earlierEntries)
        if (entry.seq >= seq && entry.seq < first) entry,
    ];
    transcript.prepend(
      agentId,
      page,
      hasEarlier: earlierEntries.any((entry) => entry.seq < seq),
    );
  }

  /// What [reportReply] answers: what would go, as the backend has it.
  var replyReport = ReplyReport(
    text: 'A reply',
    model: 'Claude Opus 4.8',
    version: 'v0.1.17',
  );

  /// Why [reportReply] refuses a send, when it does.
  RequestFailure? refuseReport;

  @override
  Future<ReplyReport> reportReply({
    String agentId = '',
    String chatId = '',
    required int seq,
    String note = '',
    bool send = false,
  }) async {
    await _record(
      ClientMessage(
        reportReply: ReportReply(
          agentId: agentId,
          chatId: chatId,
          seq: Int64(seq),
          note: note,
          send: send,
        ),
      ),
    );
    if (send && refuseReport != null) throw refuseReport!;
    return replyReport.deepCopy()..note = note;
  }

  /// The code [createPairing] answers.
  var pairingCode = PairingCode(
    code:
        'factory://100.64.0.2:7443?t=${'a' * 64}&fp=${'b' * 64}&name=mac-mini',
    deviceId: 'd9',
  );

  @override
  Future<PairingCode> createPairing(String name, String host) async {
    await _record(
      ClientMessage(
        createPairing: CreatePairing(name: name, host: host),
      ),
    );
    return pairingCode;
  }

  /// What [showPairingCode] answers, by pairing id; a pairing not in it is
  /// refused as no longer waiting.
  final shownCodes = <String, PairingCode>{};

  @override
  Future<PairingCode> showPairingCode(String pairingId) async {
    await _record(
      ClientMessage(showPairingCode: ShowPairingCode(pairingId: pairingId)),
    );
    final code = shownCodes[pairingId];
    if (code == null) {
      throw const RequestFailure(
        'That pairing no longer waits.',
        code: ErrorCode.ERROR_CODE_NOT_FOUND,
      );
    }
    return code;
  }

  @override
  Future<void> skipModelStep() =>
      _record(ClientMessage(setOnboarding: SetOnboarding(skipModel: true)));

  /// What [addComputer] answers: the computer it adds, as [onSend] puts it
  /// in the Workspace.
  var computerJoin = ComputerJoin(computerId: 'c1');

  @override
  Future<ComputerJoin> addComputer(String name, {String ssh = ''}) async {
    await _record(
      ClientMessage(
        addComputer: AddComputer(name: name, ssh: ssh.isEmpty ? null : ssh),
      ),
    );
    return computerJoin;
  }

  @override
  Future<ComputerJoin> newJoinCommand(String computerId) async {
    await _record(
      ClientMessage(addComputer: AddComputer(computerId: computerId)),
    );
    return computerJoin;
  }

  @override
  Future<void> joinComputerOverSsh(String computerId) => _record(
    ClientMessage(
      joinComputerOverSsh: JoinComputerOverSsh(computerId: computerId),
    ),
  );

  @override
  Future<void> removeComputer(String computerId) => _record(
    ClientMessage(removeComputer: RemoveComputer(computerId: computerId)),
  );

  @override
  Future<void> placeAgent(String agentId, String computerId) => _record(
    ClientMessage(
      placeAgent: PlaceAgent(agentId: agentId, computerId: computerId),
    ),
  );

  @override
  Future<void> unpairDevice(String deviceId) =>
      _record(ClientMessage(unpairDevice: UnpairDevice(deviceId: deviceId)));

  @override
  Future<void> confirmDevice(String deviceId) =>
      _record(ClientMessage(confirmDevice: ConfirmDevice(deviceId: deviceId)));

  @override
  Future<void> confirmThisDevice(String assertion) => _record(
    ClientMessage(confirmDevice: ConfirmDevice(assertion: assertion)),
  );

  @override
  Future<void> approveDevice(String deviceId, String number) => _record(
    ClientMessage(
      approveDevice: ApproveDevice(deviceId: deviceId, number: number),
    ),
  );

  @override
  Future<void> denyDevice(String deviceId) =>
      _record(ClientMessage(denyDevice: DenyDevice(deviceId: deviceId)));

  @override
  Future<void> decideOrgRequest(String id, OrgRequestAnswer answer) => _record(
    ClientMessage(
      decideOrgRequest: DecideOrgRequest(id: id, answer: answer),
    ),
  );

  @override
  Future<void> cancelPairing(String deviceId) =>
      _record(ClientMessage(cancelPairing: CancelPairing(deviceId: deviceId)));

  @override
  Future<void> listThreads(String path, {String computerId = ''}) => _record(
    ClientMessage(
      listThreads: ListThreads(path: path, computerId: computerId),
    ),
  );

  /// The thread [createThread] answers: as asked, with ids t1, t2…
  var _threads = 0;

  @override
  Future<Thread> createThread(CreateThread thread) async {
    await _record(ClientMessage(createThread: thread));
    return Thread(
      id: 't${++_threads}',
      agentId: thread.agentId,
      path: thread.path,
      computerId: thread.computerId,
      kind: thread.kind,
      versionSha256: thread.versionSha256,
      selectors: thread.selectors,
      status: ThreadStatus.THREAD_STATUS_OPEN,
      comments: [ThreadComment(body: thread.body, draft: !thread.sendNow)],
    );
  }

  @override
  Future<void> replyThread(
    String threadId,
    String body, {
    bool sendNow = false,
  }) => _record(
    ClientMessage(
      replyThread: ReplyThread(
        threadId: threadId,
        body: body,
        sendNow: sendNow,
      ),
    ),
  );

  @override
  Future<void> editComment(String commentId, String body) => _record(
    ClientMessage(
      editComment: EditComment(commentId: commentId, body: body),
    ),
  );

  @override
  Future<void> deleteComment(String commentId) => _record(
    ClientMessage(deleteComment: DeleteComment(commentId: commentId)),
  );

  @override
  Future<void> setThreadStatus(String threadId, {required bool resolved}) =>
      _record(
        ClientMessage(
          setThreadStatus: SetThreadStatus(
            threadId: threadId,
            resolved: resolved,
          ),
        ),
      );

  @override
  Future<void> readdressThread(String threadId, String agentId) => _record(
    ClientMessage(
      readdressThread: ReaddressThread(threadId: threadId, agentId: agentId),
    ),
  );

  @override
  Future<void> reattachThread(ReattachThread reattach) =>
      _record(ClientMessage(reattachThread: reattach));

  @override
  Future<void> sendComments(
    String agentId,
    String path, {
    String computerId = '',
  }) => _record(
    ClientMessage(
      sendComments: SendComments(
        agentId: agentId,
        path: path,
        computerId: computerId,
      ),
    ),
  );

  @override
  Future<void> decideSuggestion(
    String threadId, {
    required bool accept,
    String comment = '',
    bool reply = false,
  }) => _record(
    ClientMessage(
      decideSuggestion: DecideSuggestion(
        threadId: threadId,
        // A reply (#370) is never an accept, to an older Claktory too.
        accept: accept && !reply,
        comment: comment,
        reply: reply,
      ),
    ),
  );

  @override
  Future<void> setRemoteAccess(bool on, {int port = 0, String? listen}) =>
      _record(
        ClientMessage(
          setRemoteAccess: SetRemoteAccess(on: on, port: port, listen: listen),
        ),
      );

  @override
  Future<void> setLookup(Lookup lookup) =>
      _record(ClientMessage(setRemoteAccess: SetRemoteAccess(lookup: lookup)));

  @override
  Future<void> updateSettings(UpdateSettings update) =>
      _record(ClientMessage(updateSettings: update));

  @override
  Future<void> sendTestNotification() =>
      _record(ClientMessage(sendTestNotification: SendTestNotification()));

  @override
  Future<void> startLogin(StartLogin start) =>
      _record(ClientMessage(startLogin: start));

  @override
  Future<void> answerLogin(String text) =>
      _record(ClientMessage(answerLogin: AnswerLogin(text: text)));

  @override
  Future<void> cancelLogin() =>
      _record(ClientMessage(cancelLogin: CancelLogin()));

  @override
  Future<void> refreshModels([String providerId = '']) => _record(
    ClientMessage(refreshModels: RefreshModels(providerId: providerId)),
  );

  @override
  Future<void> providersShown() =>
      _record(ClientMessage(providersShown: ProvidersShown()));

  @override
  Future<void> addModel(String model) =>
      _record(ClientMessage(addModel: AddModel(model: model)));

  @override
  Future<void> restoreBackendService() =>
      _record(ClientMessage(restoreBackendService: RestoreBackendService()));

  @override
  Future<void> stopEngine({required bool quitting}) =>
      _record(ClientMessage(stopEngine: StopEngine(quitting: quitting)));

  /// What History (#458) reads: the overview, then [historyPages] one
  /// after another; until [historyReply] is set it stays loading.
  HistoryOverview? historyReply;
  var historyPages = <HistoryEvents>[];

  /// Set, pages wait for it.
  Future<void>? historyHold;

  @override
  Future<HistoryOverview> historyOverview({String project = ''}) async {
    await _record(
      ClientMessage(getHistoryOverview: GetHistoryOverview(projectId: project)),
    );
    return historyReply ?? Completer<HistoryOverview>().future;
  }

  @override
  Future<HistoryEvents> historyEvents({
    List<int> cursor = const [],
    Int64? untilMs,
    int limit = 0,
    bool runs = true,
    String project = '',
  }) async {
    await _record(
      ClientMessage(
        getHistoryEvents: GetHistoryEvents(
          afterCursor: cursor,
          untilMs: untilMs,
          projectId: project,
        ),
      ),
    );
    if (historyHold case final hold?) await hold;
    final page = cursor.isEmpty ? 0 : cursor.first;
    if (page >= historyPages.length) return HistoryEvents();
    return historyPages[page].deepCopy()
      ..nextCursor = page + 1 < historyPages.length ? [page + 1] : [];
  }

  @override
  Future<void> watchHistory(bool on, {String project = ''}) => _record(
    ClientMessage(
      watchHistory: WatchHistory(on: on, projectId: project),
    ),
  );

  @override
  Future<void> signOut(String providerId, {String accountId = ''}) => _record(
    ClientMessage(
      signOut: SignOut(providerId: providerId, accountId: accountId),
    ),
  );

  @override
  Future<void> moveAccount(String providerId, String accountId, int position) =>
      _record(
        ClientMessage(
          moveAccount: MoveAccount(
            providerId: providerId,
            accountId: accountId,
            position: position,
          ),
        ),
      );

  @override
  Future<void> updateAccount(UpdateAccount update) =>
      _record(ClientMessage(updateAccount: update));

  @override
  Future<void> clearBuildCache(String path) =>
      _record(ClientMessage(clearBuildCache: ClearBuildCache(path: path)));

  @override
  Future<void> checkForUpdates({bool ifStale = false}) => _record(
    ClientMessage(checkForUpdates: CheckForUpdates(ifStale: ifStale)),
  );

  @override
  Future<void> installUpdate(String appPath) =>
      _record(ClientMessage(installUpdate: InstallUpdate(appPath: appPath)));

  /// What an approved [decideProviderRequest] answers: a sign-in for this
  /// device to run, or null.
  ProviderSignInStart? providerSignInStart;

  @override
  Future<ProviderSignInStart?> decideProviderRequest(
    String agentId,
    int seq, {
    required bool approve,
    String digest = '',
    String comment = '',
    bool reply = false,
  }) async {
    await _record(
      ClientMessage(
        decideProviderRequest: DecideProviderRequest(
          agentId: agentId,
          seq: Int64(seq),
          approve: approve,
          digest: approve ? digest : '',
          comment: comment,
          reply: reply,
        ),
      ),
    );
    return approve ? providerSignInStart : null;
  }

  @override
  Future<void> decideUpdateRequest(
    String agentId,
    int seq, {
    required bool approve,
    String digest = '',
    String comment = '',
    bool reply = false,
    String appPath = '',
  }) => _record(
    ClientMessage(
      decideUpdateRequest: DecideUpdateRequest(
        agentId: agentId,
        seq: Int64(seq),
        approve: approve,
        digest: approve ? digest : '',
        comment: comment,
        reply: reply,
        appPath: appPath,
      ),
    ),
  );

  @override
  Future<void> focusProject(String projectId) =>
      _record(ClientMessage(focusProject: FocusProject(projectId: projectId)));

  @override
  Future<void> expandFolder(
    String projectId,
    String path,
    bool expanded, {
    String folderId = '',
    String agentId = '',
  }) => _record(
    ClientMessage(
      expandFolder: ExpandFolder(
        projectId: projectId,
        path: path,
        expanded: expanded,
        folderId: folderId.isEmpty ? null : folderId,
        agentId: agentId.isEmpty ? null : agentId,
      ),
    ),
  );

  /// What [arrangeAgent] answers: null as an older backend would.
  Arranged? arranged = Arranged(token: 'moved');

  @override
  Future<Arranged?> arrangeAgent(ArrangeAgent arrange) async {
    await _record(ClientMessage(arrangeAgent: arrange));
    return arranged;
  }

  @override
  Future<void> restoreArrangement(String token) => _record(
    ClientMessage(restoreArrangement: RestoreArrangement(token: token)),
  );

  /// What [previewArrange] answers.
  ArrangePreview arrangePreview = ArrangePreview();

  @override
  Future<ArrangePreview> previewArrange(ArrangeAgent arrange) async {
    await _record(
      ClientMessage(
        previewArrange: PreviewArrange(
          agentId: arrange.agentId,
          parentId: arrange.parentId,
          beforeId: arrange.beforeId,
          projectId: arrange.hasProjectId() ? arrange.projectId : null,
        ),
      ),
    );
    return arrangePreview;
  }

  @override
  Future<void> setAgentCollapsed(String agentId, bool collapsed) => _record(
    ClientMessage(
      setAgentCollapsed: SetAgentCollapsed(
        agentId: agentId,
        collapsed: collapsed,
      ),
    ),
  );

  @override
  Future<void> createFolder(CreateFolder folder) =>
      _record(ClientMessage(createFolder: folder));

  @override
  Future<void> updateFolder(UpdateFolder update) =>
      _record(ClientMessage(updateFolder: update));

  @override
  Future<void> deleteFolder(String projectId, String folderId) => _record(
    ClientMessage(
      deleteFolder: DeleteFolder(projectId: projectId, folderId: folderId),
    ),
  );

  @override
  Future<void> setFolderCollapsed(
    String projectId,
    String folderId,
    bool collapsed,
  ) => _record(
    ClientMessage(
      setFolderCollapsed: SetFolderCollapsed(
        projectId: projectId,
        folderId: folderId,
        collapsed: collapsed,
      ),
    ),
  );

  @override
  Future<void> setProjectCollapsed(String projectId, bool collapsed) => _record(
    ClientMessage(
      setProjectCollapsed: SetProjectCollapsed(
        projectId: projectId,
        collapsed: collapsed,
      ),
    ),
  );

  @override
  Future<void> setHighlights(bool on) =>
      _record(ClientMessage(setHighlights: SetHighlights(on: on)));

  @override
  Future<void> setKeepAwake(bool on) =>
      _record(ClientMessage(setKeepAwake: SetKeepAwake(on: on)));

  @override
  Future<void> setCommandContainment(bool on) => _record(
    ClientMessage(setCommandContainment: SetCommandContainment(on: on)),
  );

  @override
  Future<void> setAttribution(bool on) =>
      _record(ClientMessage(setAttribution: SetAttribution(on: on)));

  @override
  Future<void> setLidClosed({required bool on}) =>
      _record(ClientMessage(setLidClosed: SetLidClosed(on: on)));

  @override
  Future<void> screenOpened(String id, bool opened) => _record(
    ClientMessage(
      screenOpened: ScreenOpened(id: id, opened: opened),
    ),
  );

  @override
  Future<void> setZoom(double zoom) =>
      _record(ClientMessage(setZoom: SetZoom(zoom: zoom)));

  @override
  Future<void> setFileCache(int bytes) =>
      _record(ClientMessage(setFileCache: SetFileCache(bytes: Int64(bytes))));

  @override
  Future<void> shuffleAvatar({int? choice}) =>
      _record(ClientMessage(shuffleAvatar: ShuffleAvatar(choice: choice)));

  /// What [useUsageReset] answers.
  var usageResetAnswer = UsageResetAnswer(reset: true, message: 'Reset.');

  @override
  Future<UsageResetAnswer> useUsageReset(UseUsageReset use) async {
    await _record(ClientMessage(useUsageReset: use));
    return usageResetAnswer;
  }

  @override
  Future<void> runCommand(String agentId, String name, String args) => _record(
    ClientMessage(
      runCommand: RunCommand(agentId: agentId, name: name, args: args),
    ),
  );

  @override
  Future<void> openPanel(String agentId, String extensionId) => _record(
    ClientMessage(
      openPanel: OpenPanel(agentId: agentId, extensionId: extensionId),
    ),
  );

  @override
  Future<void> viewPanel(String agentId, String extensionId) => _record(
    ClientMessage(
      viewPanel: ViewPanel(agentId: agentId, extensionId: extensionId),
    ),
  );

  @override
  Future<void> watchFiles(String projectId) =>
      _record(ClientMessage(watchFiles: WatchFiles(projectId: projectId)));

  @override
  Future<void> showAllFiles(String projectId, bool showAll) => _record(
    ClientMessage(
      showAllFiles: ShowAllFiles(projectId: projectId, showAll: showAll),
    ),
  );

  // The vault, as the backend keeps it.

  /// What [revealSecret] answers, by secret id.
  final secretValues = <String, List<SecretEntry>>{};

  /// What [previewEnv] answers.
  var envPreview = EnvPreview();

  /// The key [unlockVault] takes; anything else is refused as the backend
  /// does.
  var unlockKey = 'ABCD-EFGH-IJKL-MNOP';

  @override
  Future<void> unlockVault(String key) async {
    await _record(ClientMessage(unlockVault: UnlockVault(passphrase: key)));
    if (key != unlockKey) {
      throw const RequestFailure(
        "That passphrase isn't right.",
        code: ErrorCode.ERROR_CODE_WRONG_PROOF,
      );
    }
  }

  @override
  Future<void> createSecret(
    String name,
    String description,
    List<SecretEntry> entries, {
    bool askEachTime = false,
    List<String> sites = const [],
  }) => _record(
    ClientMessage(
      createSecret: CreateSecret(
        name: name,
        description: description,
        entries: entries,
        askEachTime: askEachTime,
        sites: sites,
      ),
    ),
  );

  @override
  Future<void> setSecretSites(String id, List<String> sites) => _record(
    ClientMessage(
      setSecretSites: SetSecretSites(id: id, sites: sites),
    ),
  );

  @override
  Future<void> addGoal(String agentId, String text) => _record(
    ClientMessage(
      addGoal: AddGoal(agentId: agentId, text: text),
    ),
  );

  @override
  Future<void> updateGoal(
    String agentId,
    int goalId, {
    String? text,
    ChecklistStatus? status,
    bool remove = false,
  }) => _record(
    ClientMessage(
      updateGoal: UpdateGoal(
        agentId: agentId,
        goalId: goalId,
        text: text,
        status: status,
        remove: remove,
      ),
    ),
  );

  @override
  Future<void> setSecretAskEachTime(String id, bool on) => _record(
    ClientMessage(
      setSecretAskEachTime: SetSecretAskEachTime(id: id, askEachTime: on),
    ),
  );

  @override
  Future<void> updateSecret(
    String id,
    String name,
    String description, [
    List<SecretEntry> entries = const [],
  ]) => _record(
    ClientMessage(
      updateSecret: UpdateSecret(
        id: id,
        name: name,
        description: description,
        entries: entries,
      ),
    ),
  );

  @override
  Future<void> seeThreadComments(List<String> commentIds) => _record(
    ClientMessage(seeThreadComments: SeeThreadComments(commentIds: commentIds)),
  );

  @override
  Future<void> deleteSecret(String id) =>
      _record(ClientMessage(deleteSecret: DeleteSecret(id: id)));

  @override
  Future<void> grantSecret(
    String id,
    String agentId, {
    bool fillOnly = false,
  }) => _record(
    ClientMessage(
      grantSecret: GrantSecret(id: id, agentId: agentId, fillOnly: fillOnly),
    ),
  );

  @override
  Future<void> revokeSecret(
    String id,
    String agentId, {
    bool stopRunningTasks = false,
  }) => _record(
    ClientMessage(
      revokeSecret: RevokeSecret(
        id: id,
        agentId: agentId,
        stopRunningTasks: stopRunningTasks,
      ),
    ),
  );

  @override
  Future<List<SecretEntry>> revealSecret(String id) async {
    await _record(ClientMessage(revealSecret: RevealSecret(id: id)));
    return secretValues[id] ?? const [];
  }

  @override
  Future<EnvPreview> previewEnv(String text) async {
    await _record(ClientMessage(previewEnv: PreviewEnv(text: text)));
    return envPreview;
  }

  @override
  Future<void> importEnv(
    String text,
    String name,
    String description, {
    bool onePerVariable = false,
  }) => _record(
    ClientMessage(
      importEnv: ImportEnv(
        text: text,
        name: name,
        description: description,
        onePerVariable: onePerVariable,
      ),
    ),
  );

  @override
  Future<void> secretRequestDone(String agentId, String requestId) => _record(
    ClientMessage(
      secretRequestDone: SecretRequestDone(
        agentId: agentId,
        requestId: requestId,
      ),
    ),
  );

  @override
  Future<void> decideSecretRequest(
    String agentId,
    String requestId, {
    required bool approve,
    List<SecretEntry> entries = const [],
    String comment = '',
    String secretId = '',
    String name = '',
    String description = '',
    Map<String, String> aliases = const {},
    bool asIs = false,
    bool approveOnly = false,
    bool? askEachTime,
    int passwordLength = 0,
    bool deleteOriginals = false,
    bool grantToAsker = false,
    bool reply = false,
    bool askWhatFailed = false,
    int? revision,
  }) => _record(
    ClientMessage(
      decideSecretRequest: DecideSecretRequest(
        agentId: agentId,
        requestId: requestId,
        approve: approve,
        entries: entries,
        comment: comment,
        secretId: secretId,
        name: name,
        description: description,
        aliases: aliases.entries,
        asIs: asIs,
        approveOnly: approveOnly,
        askEachTime: askEachTime,
        passwordLength: passwordLength,
        deleteOriginals: deleteOriginals,
        grantToAsker: grantToAsker,
        reply: reply,
        askWhatFailed: askWhatFailed ? true : null,
        revision: revision,
      ),
    ),
  );

  /// What [listSecretUses] answers.
  var secretUses = <SecretUse>[];

  @override
  Future<List<SecretUse>> listSecretUses(String id, {int limit = 0}) async {
    await _record(
      ClientMessage(
        listSecretUses: ListSecretUses(id: id, limit: limit),
      ),
    );
    return secretUses;
  }

  @override
  Future<void> accountSignIn(String email) =>
      _record(ClientMessage(accountSignIn: AccountSignIn(email: email)));

  @override
  Future<void> accountVerify(String code) =>
      _record(ClientMessage(accountVerify: AccountVerify(code: code)));

  @override
  Future<void> accountResend() =>
      _record(ClientMessage(accountResend: AccountResend()));

  @override
  Future<void> accountSignOut() =>
      _record(ClientMessage(accountSignOut: AccountSignOut()));

  @override
  Future<void> accountSignInCancel() =>
      _record(ClientMessage(accountSignInCancel: AccountSignInCancel()));

  @override
  Future<void> setAccountService(String url) =>
      _record(ClientMessage(setAccountService: SetAccountService(url: url)));

  /// What [showRecoveryKey] answers.
  var recoveryKey = 'ABCD-EFGH-IJKL-MNOP';

  @override
  Future<String> showRecoveryKey() async {
    await _record(ClientMessage(showRecoveryKey: ShowRecoveryKey()));
    return recoveryKey;
  }

  /// What [proveAllowedDevice] answers: this Claktory's word, a
  /// payload of its own and a stand-in signature.
  var allowedWord = '';

  @override
  Future<String> proveAllowedDevice(String requestId) async {
    await _record(
      ClientMessage(
        proveAllowedDevice: ProveAllowedDevice(requestId: requestId),
      ),
    );
    return allowedWord;
  }

  /// What [checkRecoveryKey] answers.
  var recoveryKeyCheck = RecoveryKeyCheck(
    checkId: 'check-1',
    group: 3,
    groups: 8,
  );

  @override
  Future<RecoveryKeyCheck> checkRecoveryKey() async {
    await _record(ClientMessage(checkRecoveryKey: CheckRecoveryKey()));
    return recoveryKeyCheck;
  }

  @override
  Future<void> confirmRecoveryKey(String checkId, String typed) => _record(
    ClientMessage(
      confirmRecoveryKey: ConfirmRecoveryKey(checkId: checkId, typed: typed),
    ),
  );

  @override
  Future<void> useRecoveryKey() =>
      _record(ClientMessage(useRecoveryKey: UseRecoveryKey()));

  /// What [newAccountRecoveryKey] answers for what it was asked.
  String Function(NewRecoveryKey asked) recoveryStatement = (_) => '';

  @override
  Future<String> newAccountRecoveryKey({
    required String publicKey,
    required String deviceKey,
  }) async {
    final asked = NewRecoveryKey(publicKey: publicKey, deviceKey: deviceKey);
    await _record(ClientMessage(newRecoveryKey: asked));
    return recoveryStatement(asked);
  }

  @override
  Future<void> publishRecoveryKey({
    required String deviceKey,
    required String deviceSig,
  }) => _record(
    ClientMessage(
      publishRecoveryKey: PublishRecoveryKey(
        deviceKey: deviceKey,
        deviceSig: deviceSig,
      ),
    ),
  );

  /// What [startConnect] answers (Priya's connectors_test).
  var connectStarted = ConnectStarted(
    flowId: 'flow-1',
    url: 'https://dash.cloudflare.com/oauth2/auth?state=s',
  );

  @override
  Future<ConnectStarted> startConnect(StartConnect start) async {
    await _record(ClientMessage(startConnect: start));
    return connectStarted;
  }

  @override
  Future<void> finishConnect(
    String flowId,
    String callbackUrl, {
    String token = '',
  }) => _record(
    ClientMessage(
      finishConnect: FinishConnect(
        flowId: flowId,
        callbackUrl: callbackUrl,
        token: token,
      ),
    ),
  );

  @override
  Future<void> cancelConnect(String flowId) =>
      _record(ClientMessage(cancelConnect: CancelConnect(flowId: flowId)));

  @override
  Future<void> dismissConnectProposal(
    String proposalId, {
    String comment = '',
    bool reply = false,
  }) => _record(
    ClientMessage(
      dismissConnectProposal: DismissConnectProposal(
        proposalId: proposalId,
        comment: comment,
        reply: reply,
      ),
    ),
  );

  /// What [loadUsage] answers (Priya's usage_view_test).
  var usageReport = UsageReport();

  @override
  Future<UsageReport> loadUsage(LoadUsage ask) async {
    await _record(ClientMessage(loadUsage: ask));
    return usageReport;
  }

  /// Browser control's log, newest first, as [listBrowserLog] pages
  /// through it.
  var browserLog = <BrowserLogEntry>[];

  @override
  Future<BrowserLog> listBrowserLog(ListBrowserLog ask) async {
    await _record(ClientMessage(listBrowserLog: ask));
    final matching = [
      for (final entry in browserLog)
        if ((ask.beforeMs == 0 ||
                entry.atMs < ask.beforeMs ||
                (entry.atMs == ask.beforeMs &&
                    ask.beforeId != 0 &&
                    entry.id < ask.beforeId)) &&
            (ask.agentId.isEmpty || entry.agentId == ask.agentId))
          entry,
    ];
    final limit = ask.limit == 0 ? 100 : ask.limit;
    return BrowserLog(
      entries: matching.take(limit),
      more: matching.length > limit,
    );
  }

  @override
  Future<void> clearBrowserLog() async {
    await _record(ClientMessage(clearBrowserLog: ClearBrowserLog()));
    browserLog = [];
  }

  @override
  Future<void> setDiagnostics(SetDiagnostics ask) =>
      _record(ClientMessage(setDiagnostics: ask));

  @override
  Future<void> setPipeForward(SetPipeForward ask) =>
      _record(ClientMessage(setPipeForward: ask));

  @override
  Future<void> saveReportType(SaveReportType ask) =>
      _record(ClientMessage(saveReportType: ask));

  @override
  Future<void> deleteReportType(String id) =>
      _record(ClientMessage(deleteReportType: DeleteReportType(id: id)));

  @override
  Future<void> setSpendCap(SetSpendCap ask) =>
      _record(ClientMessage(setSpendCap: ask));

  @override
  Future<void> setReportReader(SetReportReader ask) =>
      _record(ClientMessage(setReportReader: ask));

  @override
  void withdrawPairing() =>
      unawaited(_record(ClientMessage(withdrawPairing: WithdrawPairing())));

  @override
  Future<void> decidePipeReports(String pipeId, {required bool send}) =>
      _record(
        ClientMessage(
          decidePipeReports: DecidePipeReports(pipeId: pipeId, send: send),
        ),
      );

  /// What [listPipeReports] pages through, newest first.
  var pipeReports = <PipeReport>[];

  /// The kinds' older versions [listPipeReports] answers with.
  var pipeReportSchemas = <ReportSchema>[];

  @override
  Future<PipeReportPage> listPipeReports(ListPipeReports ask) async {
    await _record(ClientMessage(listPipeReports: ask));
    final matching = [
      for (final report in pipeReports)
        if ((ask.pipeId.isEmpty || report.pipeId == ask.pipeId) &&
            (ask.recipientId.isEmpty ||
                report.recipientId == ask.recipientId) &&
            (ask.beforeId == 0 || report.id < ask.beforeId))
          report,
    ];
    final limit = ask.limit == 0 ? 50 : ask.limit;
    return PipeReportPage(
      reports: matching.take(limit),
      more: matching.length > limit,
      schemas: pipeReportSchemas,
    );
  }

  /// What [listNeedsYouHistory] answers: those matching the query (by
  /// agent name, title or reply), as the backend would.
  var needsYouHistory = <NeedsYouRecord>[];

  /// Set, [listNeedsYouHistory] refuses with it.
  String? refuseHistory;

  @override
  Future<NeedsYouHistory> listNeedsYouHistory(ListNeedsYouHistory ask) async {
    await _record(ClientMessage(listNeedsYouHistory: ask));
    if (refuseHistory case final why?) throw RequestFailure(why);
    final query = ask.query.toLowerCase();
    final matching = [
      for (final record in needsYouHistory)
        if ((ask.beforeMs == 0 || record.decidedMs < ask.beforeMs) &&
            (query.isEmpty ||
                record.agentName.toLowerCase().contains(query) ||
                record.title.toLowerCase().contains(query) ||
                record.reply.toLowerCase().contains(query)))
          record,
    ];
    final limit = ask.limit == 0 ? 50 : ask.limit;
    return NeedsYouHistory(
      records: matching.take(limit),
      more: matching.length > limit,
    );
  }

  /// What [resolveAgentPaths] says of each path, by "agent/written";
  /// missing, nothing is there.
  final agentPaths = <String, AgentPath>{};

  @override
  Future<List<AgentPath>> resolveAgentPaths(
    String agentId,
    List<String> paths,
  ) async {
    await _record(
      ClientMessage(
        resolveAgentPaths: ResolveAgentPaths(agentId: agentId, paths: paths),
      ),
    );
    return [
      for (final written in paths)
        agentPaths['$agentId/$written'] ?? AgentPath(written: written),
    ];
  }

  /// What [diffReviewFile] answers, by "agent/seq"; missing, it refuses.
  final reviewDiffs = <String, ReviewFileDiff>{};

  @override
  Future<ReviewFileDiff> diffReviewFile(String agentId, Int64 seq) async {
    await _record(
      ClientMessage(
        diffReviewFile: DiffReviewFile(agentId: agentId, seq: seq),
      ),
    );
    final diff = reviewDiffs['$agentId/$seq'];
    if (diff == null) {
      throw const RequestFailure("This review's changes can't be read.");
    }
    return diff;
  }

  /// What [listDeviceActivity] pages through, newest first: the rows, their
  /// sessions and devices, filtered and paged as the backend would.
  var deviceActivity = DeviceActivity();

  /// Set, [listDeviceActivity] refuses with it.
  String? refuseActivity;

  @override
  Future<DeviceActivity> listDeviceActivity({
    String deviceId = '',
    int beforeId = 0,
    String search = '',
    bool watch = false,
    int limit = 0,
  }) async {
    await _record(
      ClientMessage(
        listDeviceActivity: ListDeviceActivity(
          deviceId: deviceId,
          beforeId: Int64(beforeId),
          search: search,
          watch: watch,
          limit: limit,
        ),
      ),
    );
    if (refuseActivity case final why?) throw RequestFailure(why);
    final words = search.toLowerCase().split(' ').where((w) => w.isNotEmpty);
    final matching = [
      for (final row in deviceActivity.rows)
        if ((deviceId.isEmpty || row.deviceId == deviceId) &&
            (beforeId == 0 || row.id < beforeId) &&
            words.every(
              (word) => [
                row.text,
                row.about,
                row.deviceName,
              ].any((field) => field.toLowerCase().contains(word)),
            ))
          row,
    ];
    final most = limit == 0 ? 200 : limit;
    final page = matching.take(most).toList();
    final sessions = {for (final row in page) row.sessionId};
    return DeviceActivity(
      rows: page,
      sessions: [
        for (final session in deviceActivity.sessions)
          if (sessions.contains(session.id) ||
              deviceId.isNotEmpty && session.deviceId == deviceId ||
              deviceId.isEmpty && deviceActivity.rows.isEmpty)
            session,
      ],
      devices: deviceActivity.devices,
      more: matching.length > most,
    );
  }

  /// What [undoAppAccessChange] answers; History's records of the change
  /// it undoes are marked undone, as the backend's would be.
  var appAccessUndone = AppAccessUndone(changeId: 'undo-1');

  /// Set, [undoAppAccessChange] refuses with it.
  String? refuseUndo;

  @override
  Future<AppAccessUndone> undoAppAccessChange(String changeId) async {
    await _record(
      ClientMessage(
        undoAppAccessChange: UndoAppAccessChange(changeId: changeId),
      ),
    );
    if (refuseUndo case final why?) throw RequestFailure(why);
    for (final record in needsYouHistory) {
      if (record.appChangeId == changeId) record.undone = true;
    }
    return appAccessUndone;
  }

  /// What [listAppFiles] answers, filtered by its query's words as the
  /// backend would.
  var appFiles = <AppFileChoice>[];
  var appFilesTruncated = false;

  @override
  Future<AppFiles> listAppFiles(String appId, {String query = ''}) async {
    await _record(
      ClientMessage(
        listAppFiles: ListAppFiles(appId: appId, query: query),
      ),
    );
    final words = query.toLowerCase().split(RegExp(r'\s+'))
      ..removeWhere((word) => word.isEmpty);
    return AppFiles(
      files: [
        for (final file in appFiles)
          if (words.every(file.label.toLowerCase().contains)) file,
      ],
      truncated: appFilesTruncated,
    );
  }

  /// Each app's view as OpenAppView answers it, by app id; an app missing
  /// is asked of the backend, which never answers here.
  final appSurfaces = <String, AppSurfaceData>{};

  @override
  Future<AppSurfaceData> openView({
    required String appId,
    required String view,
    required String params,
    required List<String> catalogs,
  }) async {
    final surface = appSurfaces[appId];
    if (surface == null) {
      return super.openView(
        appId: appId,
        view: view,
        params: params,
        catalogs: catalogs,
      );
    }
    await _record(
      ClientMessage(
        openAppView: OpenAppView(
          appId: appId,
          view: view,
          params: params,
          catalogs: catalogs,
        ),
      ),
    );
    return surface;
  }

  bool _answered(String surfaceId) =>
      appSurfaces.values.any((surface) => surface.surfaceId == surfaceId);

  @override
  Future<void> actInView(String surfaceId, String message) =>
      _answered(surfaceId)
      ? _record(
          ClientMessage(
            appViewAction: AppViewAction(
              surfaceId: surfaceId,
              message: message,
            ),
          ),
        )
      : super.actInView(surfaceId, message);

  @override
  Future<void> closeView(String surfaceId) => _answered(surfaceId)
      ? _record(ClientMessage(closeAppView: CloseAppView(surfaceId: surfaceId)))
      : super.closeView(surfaceId);

  /// Each agent's checklist, as GetChecklist answers; an agent missing has
  /// Checklist off.
  final checklists = <String, Checklist>{};

  @override
  Future<Checklist?> getChecklist(String agentId) async {
    await _record(ClientMessage(getChecklist: GetChecklist(agentId: agentId)));
    return checklists[agentId];
  }

  /// The tasks each agent sees, as ListTasks answers; an agent missing has
  /// Tasks off.
  final taskLists = <String, Tasks>{};

  @override
  Future<Tasks?> listTasks(String agentId) async {
    await _record(ClientMessage(listTasks: ListTasks(agentId: agentId)));
    return taskLists[agentId];
  }

  /// Every agent's monitors, as ListMonitors answers: filtered here by
  /// agent, project (from the workspace) and state, as the backend does.
  final monitorList = <AgentMonitor>[];

  @override
  Future<MonitorList> listMonitors({
    String agentId = '',
    String projectId = '',
    List<MonitorState> states = const [],
  }) async {
    await _record(
      ClientMessage(
        listMonitors: ListMonitors(
          agentId: agentId,
          projectId: projectId,
          states: states,
        ),
      ),
    );
    String projectOf(String id) =>
        workspace.workspace.agents
            .where((agent) => agent.id == id)
            .firstOrNull
            ?.projectId ??
        '';
    return MonitorList(
      monitors: [
        for (final item in monitorList)
          if ((agentId.isEmpty || item.agentId == agentId) &&
              (projectId.isEmpty || projectOf(item.agentId) == projectId) &&
              (states.isEmpty || states.contains(item.monitor.state)))
            item,
      ],
    );
  }

  /// Each monitor's history by 'agent/number', newest first; pages of
  /// [monitorHistoryPage].
  final monitorHistories = <String, List<MonitorEvent>>{};
  var monitorHistoryPage = 50;

  @override
  Future<MonitorHistory> monitorHistory(
    String agentId,
    int monitorId, {
    Int64 beforeSeq = Int64.ZERO,
  }) async {
    await _record(
      ClientMessage(
        listMonitorHistory: ListMonitorHistory(
          agentId: agentId,
          monitorId: monitorId,
          beforeSeq: beforeSeq,
        ),
      ),
    );
    final events = [
      for (final event
          in monitorHistories['$agentId/$monitorId'] ?? const <MonitorEvent>[])
        if (beforeSeq == 0 || event.seq < beforeSeq) event,
    ];
    return MonitorHistory(
      agentId: agentId,
      monitorId: monitorId,
      events: events.take(monitorHistoryPage),
      more: events.length > monitorHistoryPage,
    );
  }

  /// Set, [undoModelChange] refuses with it.
  String? refuseModelUndo;

  @override
  Future<void> undoModelChange(String changeId) async {
    await _record(
      ClientMessage(undoModelChange: UndoModelChange(changeId: changeId)),
    );
    if (refuseModelUndo case final why?) throw RequestFailure(why);
    for (final record in needsYouHistory) {
      if (record.modelChangeId == changeId) record.undone = true;
    }
  }

  /// What [listQuietCopies] pages through, newest first, as the backend
  /// would.
  var quietCopies = <QuietCopy>[];

  @override
  Future<QuietCopies> listQuietCopies(
    String agentId, {
    int beforeId = 0,
    int limit = 0,
  }) async {
    await _record(
      ClientMessage(
        listQuietCopies: ListQuietCopies(
          agentId: agentId,
          beforeId: Int64(beforeId),
          limit: limit,
        ),
      ),
    );
    final older = [
      for (final copy in quietCopies)
        if (beforeId == 0 || copy.id.toInt() < beforeId) copy,
    ];
    final page = limit == 0 ? 20 : limit;
    return QuietCopies(
      agentId: agentId,
      copies: older.take(page),
      more: older.length > page,
    );
  }

  /// What [installLocalApp] answers before it's approved.
  var appPermissions = AppPermissions();

  @override
  Future<AppPermissions?> installLocalApp(
    List<int> content, {
    bool approve = false,
    String sha256 = '',
    String bundled = '',
    String link = '',
  }) async {
    await _record(
      ClientMessage(
        installLocalApp: InstallLocalApp(
          content: content,
          approve: approve,
          sha256: sha256,
          bundled: bundled,
          link: link.isEmpty ? null : link,
        ),
      ),
    );
    return approve ? null : appPermissions;
  }

  @override
  Future<void> setAppRunning(String id, bool running) => _record(
    ClientMessage(
      setAppRunning: SetAppRunning(id: id, running: running),
    ),
  );

  @override
  Future<void> setAppUpdates(String id, AppUpdates updates) => _record(
    ClientMessage(
      setAppUpdates: SetAppUpdates(appId: id, updates: updates),
    ),
  );

  @override
  Future<void> appsShown() => _record(ClientMessage(appsShown: AppsShown()));

  @override
  Future<void> uninstallApp(String id, {bool keepData = false}) => _record(
    ClientMessage(
      uninstallApp: UninstallApp(id: id, keepData: keepData),
    ),
  );

  @override
  Future<void> grantApp(String appId, String agentId, List<String> scopes) =>
      _record(
        ClientMessage(
          grantApp: GrantApp(appId: appId, agentId: agentId, scopes: scopes),
        ),
      );

  @override
  Future<void> grantAppSource(
    String appId,
    String sourceId, {
    required bool granted,
  }) => _record(
    ClientMessage(
      grantAppSource: GrantAppSource(
        appId: appId,
        sourceId: sourceId,
        granted: granted,
      ),
    ),
  );

  @override
  Future<void> setFocusLayout({
    bool? showList,
    bool? showConversation,
    bool? showReviewConversation,
  }) {
    final layout = SetFocusLayout();
    if (showList != null) layout.showList = showList;
    if (showConversation != null) layout.showConversation = showConversation;
    if (showReviewConversation != null) {
      layout.showReviewConversation = showReviewConversation;
    }
    final recorded = _record(ClientMessage(setFocusLayout: layout));
    // As the backend does: this device's layout, the parts given changed.
    final now = workspace.workspace.deepCopy();
    final device = focusDeviceId;
    final kept = focusLayoutOf(now, device).deepCopy();
    if (showList != null) kept.showList = showList;
    if (showConversation != null) kept.showConversation = showConversation;
    if (showReviewConversation != null) {
      kept.showReviewConversation = showReviewConversation;
    }
    now.settings.focusLayouts
      ..removeWhere((each) => each.device == device)
      ..add(kept);
    workspace.apply(now);
    return recorded;
  }

  @override
  Future<void> setShortcut(
    String action, {
    List<ShortcutBinding> bindings = const [],
    bool reset = false,
  }) => _record(
    ClientMessage(
      setShortcut: SetShortcut(
        action: action,
        bindings: bindings,
        reset: reset,
      ),
    ),
  );

  /// Changes the dock as the backend does: pinned at a place (moved if
  /// there already; last when out of range), or taken off it.
  @override
  Future<void> pinApp(
    String appId, {
    bool pinned = true,
    int position = -1,
  }) async {
    await _record(
      ClientMessage(
        pinApp: PinApp(appId: appId, pinned: pinned, position: position),
      ),
    );
    final now = workspace.workspace.deepCopy();
    final pins = now.pinnedApps..remove(appId);
    if (pinned) {
      pins.insert(
        position < 0 || position > pins.length ? pins.length : position,
        appId,
      );
    }
    workspace.apply(now);
  }

  @override
  Future<void> subscribeApp(
    String appId,
    String eventKind,
    List<String> agentIds,
  ) => _record(
    ClientMessage(
      subscribeApp: SubscribeApp(
        appId: appId,
        eventKind: eventKind,
        agentIds: agentIds,
      ),
    ),
  );

  @override
  Future<void> setAppSecret(String appId, String name, String value) => _record(
    ClientMessage(
      setAppSecret: SetAppSecret(appId: appId, name: name, value: value),
    ),
  );

  /// What [listConnectChoices] answers.
  var connectChoices = ConnectChoices();

  @override
  Future<ConnectChoices> listConnectChoices(String secretId) async {
    await _record(
      ClientMessage(listConnectChoices: ListConnectChoices(secretId: secretId)),
    );
    return connectChoices;
  }

  @override
  Future<void> deriveSecret(DeriveSecret derive) =>
      _record(ClientMessage(deriveSecret: derive));

  @override
  Future<void> disconnectService(String secretId, {bool revoke = false}) =>
      _record(
        ClientMessage(
          disconnectService: DisconnectService(
            secretId: secretId,
            revoke: revoke,
          ),
        ),
      );

  /// The ports [forwardPort] was asked for, and where each goes on the
  /// Claktory's machine ([forwardedTargets]: the same port unless asked
  /// for another); it answers what [forwarded] makes, by default that the
  /// Claktory can't forward.
  final forwardedPorts = <int>[];
  final forwardedTargets = <int>[];
  Future<PortForward> Function(int port) forwarded = (_) async =>
      throw const ForwardFailure(ForwardProblem.unsupported);

  @override
  Future<PortForward> forwardPort(int port, {int? target}) {
    forwardedPorts.add(port);
    forwardedTargets.add(target ?? port);
    return forwarded(port);
  }

  // Pipes (#196, Priya's pipes_test).

  /// What [createPipeInvite] answers.
  PipeInvite pipeInvite = PipeInvite(
    pipeId: 'p1',
    code: 'claktory-pipe://?w=x&s=y',
  );

  @override
  Future<PipeInvite> createPipeInvite(
    String projectId,
    String name,
    String purpose, {
    String startId = '',
  }) async {
    await _record(
      ClientMessage(
        createPipeInvite: CreatePipeInvite(
          projectId: projectId,
          name: name,
          purpose: purpose,
          startId: startId,
        ),
      ),
    );
    return pipeInvite;
  }

  /// What [readPipeInvite] answers.
  PipeInvitePreview pipeInvitePreview = PipeInvitePreview();

  @override
  Future<PipeInvitePreview> readPipeInvite(String code) async {
    await _record(ClientMessage(readPipeInvite: ReadPipeInvite(code: code)));
    return pipeInvitePreview;
  }

  @override
  Future<void> acceptPipeInvite(
    String code,
    String projectId, {
    String name = '',
    String purpose = '',
    String startId = '',
  }) => _record(
    ClientMessage(
      acceptPipeInvite: AcceptPipeInvite(
        code: code,
        projectId: projectId,
        name: name,
        purpose: purpose,
        startId: startId,
      ),
    ),
  );

  @override
  Future<void> dismissPipeStart(
    String agentId,
    String startId, {
    String comment = '',
  }) => _record(
    ClientMessage(
      dismissPipeStart: DismissPipeStart(
        agentId: agentId,
        startId: startId,
        comment: comment,
      ),
    ),
  );

  @override
  Future<void> approvePipe(ApprovePipe approve) =>
      _record(ClientMessage(approvePipe: approve));

  @override
  Future<void> updatePipe(UpdatePipe update) =>
      _record(ClientMessage(updatePipe: update));

  @override
  Future<void> createPipeGroup(
    String projectId,
    String name, {
    String pipeId = '',
  }) => _record(
    ClientMessage(
      createPipeGroup: CreatePipeGroup(
        projectId: projectId,
        name: name,
        pipeId: pipeId,
      ),
    ),
  );

  @override
  Future<void> renamePipeGroup(String groupId, String name) => _record(
    ClientMessage(
      renamePipeGroup: RenamePipeGroup(groupId: groupId, name: name),
    ),
  );

  @override
  Future<void> deletePipeGroup(String groupId) => _record(
    ClientMessage(deletePipeGroup: DeletePipeGroup(groupId: groupId)),
  );

  @override
  Future<void> createProjectGroup(String name, {String projectId = ''}) =>
      _record(
        ClientMessage(
          createProjectGroup: CreateProjectGroup(
            name: name,
            projectId: projectId,
          ),
        ),
      );

  @override
  Future<void> renameProjectGroup(String groupId, String name) => _record(
    ClientMessage(
      renameProjectGroup: RenameProjectGroup(groupId: groupId, name: name),
    ),
  );

  @override
  Future<void> deleteProjectGroup(String groupId) => _record(
    ClientMessage(deleteProjectGroup: DeleteProjectGroup(groupId: groupId)),
  );

  @override
  Future<void> setProjectGroup(String projectId, String groupId) => _record(
    ClientMessage(
      setProjectGroup: SetProjectGroup(projectId: projectId, groupId: groupId),
    ),
  );

  @override
  Future<void> setProjectGroupCollapsed(String groupId, bool collapsed) =>
      _record(
        ClientMessage(
          setProjectGroupCollapsed: SetProjectGroupCollapsed(
            groupId: groupId,
            collapsed: collapsed,
          ),
        ),
      );

  @override
  Future<void> moveProjectGroup(String groupId, String beforeId) => _record(
    ClientMessage(
      moveProjectGroup: MoveProjectGroup(groupId: groupId, beforeId: beforeId),
    ),
  );

  @override
  Future<void> setPipeGroup(String pipeId, String groupId) => _record(
    ClientMessage(
      setPipeGroup: SetPipeGroup(pipeId: pipeId, groupId: groupId),
    ),
  );

  @override
  Future<void> sharePipeWebsite(SharePipeWebsite share) =>
      _record(ClientMessage(sharePipeWebsite: share));

  @override
  Future<void> pinAgent(String agentId, {String beforeId = ''}) => _record(
    ClientMessage(
      pinAgent: PinAgent(agentId: agentId, beforeId: beforeId),
    ),
  );

  @override
  Future<void> unpinAgent(String agentId) =>
      _record(ClientMessage(unpinAgent: UnpinAgent(agentId: agentId)));

  @override
  Future<void> checkProtectedPlaces(List<String> roots) => _record(
    ClientMessage(checkProtectedPlaces: CheckProtectedPlaces(roots: roots)),
  );

  @override
  Future<void> dismissProtectedPlace(String root) => _record(
    ClientMessage(dismissProtectedPlace: DismissProtectedPlace(root: root)),
  );

  @override
  Future<void> stopPipeShare(String shareId) =>
      _record(ClientMessage(stopPipeShare: StopPipeShare(shareId: shareId)));

  @override
  Future<void> setPipeShareExpiry(String shareId, int lastsS) => _record(
    ClientMessage(
      setPipeShareExpiry: SetPipeShareExpiry(
        shareId: shareId,
        lastsS: Int64(lastsS),
      ),
    ),
  );

  /// What [openPipeShare] answers: a share's one-time addresses.
  PipeShareOpened Function(String shareId) pipeShareOpened = (id) =>
      PipeShareOpened(
        shareId: id,
        url: 'http://s-abc.localhost:3000/__claktory_open?k=once',
        fallbackUrl: 'http://127.0.0.1:3000/__claktory_open?k=once',
      );

  @override
  Future<PipeShareOpened> openPipeShare(String shareId) async {
    await _record(
      ClientMessage(openPipeShare: OpenPipeShare(shareId: shareId)),
    );
    return pipeShareOpened(shareId);
  }

  @override
  Future<void> hidePipeShare(String shareId, bool hidden) => _record(
    ClientMessage(
      hidePipeShare: HidePipeShare(shareId: shareId, hidden: hidden),
    ),
  );

  /// What [checkPipeSharePort] answers about a port.
  PipeSharePort Function(int port) pipeSharePort = (port) =>
      PipeSharePort(port: port, listening: true);

  @override
  Future<PipeSharePort> checkPipeSharePort(int port) async {
    await _record(
      ClientMessage(checkPipeSharePort: CheckPipeSharePort(port: port)),
    );
    return pipeSharePort(port);
  }

  @override
  Future<void> setPipeGroupCollapsed(String groupId, bool collapsed) => _record(
    ClientMessage(
      setPipeGroupCollapsed: SetPipeGroupCollapsed(
        groupId: groupId,
        collapsed: collapsed,
      ),
    ),
  );

  @override
  Future<void> setPipeState(String pipeId, PipeAction action) => _record(
    ClientMessage(
      setPipeState: SetPipeState(pipeId: pipeId, action: action),
    ),
  );

  @override
  Future<void> acceptPipeIdentity(String pipeId, {String cardId = ''}) =>
      _record(
        ClientMessage(
          acceptPipeIdentity: AcceptPipeIdentity(
            pipeId: pipeId,
            cardId: cardId,
          ),
        ),
      );

  @override
  Future<void> selectPipe(String pipeId) =>
      _record(ClientMessage(selectPipe: SelectPipe(pipeId: pipeId)));

  @override
  Future<void> sendPipeMessage(String pipeId, String text) => _record(
    ClientMessage(
      sendPipeMessage: SendPipeMessage(pipeId: pipeId, text: text),
    ),
  );

  @override
  Future<void> decidePipeMessage(
    String pipeId,
    int seq,
    bool allow, {
    String comment = '',
    bool reply = false,
  }) => _record(
    ClientMessage(
      decidePipeMessage: DecidePipeMessage(
        pipeId: pipeId,
        seq: Int64(seq),
        // A reply (#370) is never a yes, to an older Claktory too.
        allow: allow && !reply,
        comment: comment,
        reply: reply,
      ),
    ),
  );

  @override
  Future<void> loadPipeMessages(String pipeId) => _record(
    ClientMessage(loadPipeMessages: LoadPipeMessages(pipeId: pipeId)),
  );

  @override
  Future<void> addPipeLiaison(String pipeId, String name) => _record(
    ClientMessage(
      addPipeLiaison: AddPipeLiaison(pipeId: pipeId, name: name),
    ),
  );

  /// What [fetchEntry] answers, by "agent/seq" (Priya's inbox_test).
  final entriesById = <String, Entry>{};

  @override
  Future<Entry?> fetchEntry(String agentId, int seq) async {
    await _record(
      ClientMessage(
        loadEntries: LoadEntries(
          agentId: agentId,
          beforeSeq: Int64(seq + 1),
          fromSeq: Int64(seq),
        ),
      ),
    );
    return entriesById['$agentId/$seq'];
  }

  /// What [fetchChatEntry] answers, by "chat/seq" (Priya's inbox_test).
  final chatEntriesById = <String, Entry>{};

  @override
  Future<Entry?> fetchChatEntry(String chatId, int seq) async {
    await _record(
      ClientMessage(
        loadChatEntries: LoadChatEntries(
          chatId: chatId,
          beforeSeq: Int64(seq + 1),
          fromSeq: Int64(seq),
        ),
      ),
    );
    return chatEntriesById['$chatId/$seq'];
  }

  /// What [fetchPipeMessage] answers, by "pipe/seq".
  final pipeMessagesById = <String, PipeMessage>{};

  @override
  Future<PipeMessage?> fetchPipeMessage(String pipeId, int seq) async {
    await _record(
      ClientMessage(
        loadPipeMessages: LoadPipeMessages(
          pipeId: pipeId,
          beforeSeq: Int64(seq + 1),
          limit: 1,
        ),
      ),
    );
    return pipeMessagesById['$pipeId/$seq'];
  }

  /// What [showRecoveryCodes] answers (#435 W8b); set [recoveryCodesGone]
  /// and it refuses with that instead.
  var recoveryCodes = <String>[];
  String? recoveryCodesGone;

  @override
  Future<List<String>> showRecoveryCodes(String agentId, int seq) async {
    await _record(
      ClientMessage(
        showRecoveryCodes: ShowRecoveryCodes(agentId: agentId, seq: Int64(seq)),
      ),
    );
    if (recoveryCodesGone case final gone?) throw RequestFailure(gone);
    return [...recoveryCodes];
  }

  @override
  Future<void> keepRecoveryCodes(String agentId, int seq) => _record(
    ClientMessage(
      keepRecoveryCodes: KeepRecoveryCodes(agentId: agentId, seq: Int64(seq)),
    ),
  );

  @override
  Future<void> paymentOpened(String agentId, int seq) => _record(
    ClientMessage(
      paymentOpened: PaymentOpened(agentId: agentId, seq: Int64(seq)),
    ),
  );

  @override
  Future<void> readAlerts(List<String> ids) =>
      _record(ClientMessage(readAlerts: ReadAlerts(ids: ids)));

  @override
  Future<void> answerAsk(
    String agentId,
    int seq, {
    String text = '',
    bool dismiss = false,
    bool reply = false,
    bool resolve = false,
    AskAnsweredFrom from = AskAnsweredFrom.ASK_ANSWERED_FROM_UNSPECIFIED,
    List<Attachment> attachments = const [],
    int? step,
    int? revision,
    int? talkSeen,
    bool confirmed = false,
    String choice = '',
  }) => _record(
    ClientMessage(
      answerAsk: AnswerAsk(
        agentId: agentId,
        seq: Int64(seq),
        text: text,
        dismiss: dismiss || reply,
        reply: reply,
        resolve: resolve,
        from: from,
        attachments: attachments,
        step: step,
        revision: revision == null || revision <= 0 ? null : revision,
        talkSeen: talkSeen,
        confirmed: confirmed ? true : null,
        choice: choice.isEmpty ? null : choice,
      ),
    ),
  );

  @override
  Future<void> decideSecretApproval(
    String agentId,
    int seq,
    bool allow, {
    String comment = '',
    bool reply = false,
  }) => _record(
    ClientMessage(
      decideSecretApproval: DecideSecretApproval(
        agentId: agentId,
        seq: Int64(seq),
        // A reply (#370) is never a yes, to an older Claktory too.
        allow: allow && !reply,
        comment: comment,
        reply: reply,
      ),
    ),
  );

  @override
  Future<void> sendBrowser(ClientMessage message) => _record(message);

  @override
  Future<void> decideAppGrant(
    String agentId,
    int seq, {
    required bool approve,
    String comment = '',
    bool reply = false,
  }) => _record(
    ClientMessage(
      decideAppGrant: DecideAppGrant(
        agentId: agentId,
        seq: Int64(seq),
        approve: approve,
        comment: comment,
        reply: reply,
      ),
    ),
  );

  @override
  Future<void> decideAppAccess(
    String agentId,
    int seq, {
    required bool approve,
    required String digest,
    String comment = '',
    bool reply = false,
  }) => _record(
    ClientMessage(
      decideAppAccess: DecideAppAccess(
        agentId: agentId,
        seq: Int64(seq),
        approve: approve,
        comment: comment,
        digest: approve ? digest : '',
        reply: reply,
      ),
    ),
  );

  /// What an approved [decideComputerRequest] answers: the line to run on
  /// a computer added without ssh; null for the rest.
  ComputerJoin? computerRequestJoin;

  @override
  Future<ComputerJoin?> decideComputerRequest(
    String agentId,
    int seq, {
    required bool approve,
    required String digest,
    String comment = '',
    bool reply = false,
  }) async {
    await _record(
      ClientMessage(
        decideComputerRequest: DecideComputerRequest(
          agentId: agentId,
          seq: Int64(seq),
          approve: approve,
          comment: comment,
          digest: approve ? digest : '',
          reply: reply,
        ),
      ),
    );
    return approve ? computerRequestJoin : null;
  }

  @override
  Future<void> decideOrgCreate(
    String agentId,
    int seq,
    DecideOrgCreateAction action, {
    String digest = '',
    String comment = '',
    String firstAdmin = '',
    List<int> starter = const [],
    String starterName = '',
  }) async {
    await _record(
      ClientMessage(
        decideOrgCreate: DecideOrgCreate(
          agentId: agentId,
          seq: Int64(seq),
          action: action,
          digest: digest,
          comment: comment,
          firstAdmin: firstAdmin,
          starter: starter,
          starterName: starterName,
        ),
      ),
    );
  }

  // Chats (#213).

  @override
  Future<void> createChat({String text = '', String clientId = ''}) => _record(
    ClientMessage(
      createChat: CreateChat(text: text, clientId: clientId),
    ),
  );

  @override
  Future<void> selectChat(String chatId) =>
      _record(ClientMessage(selectChat: SelectChat(chatId: chatId)));

  @override
  Future<void> sendChatMessage(
    String chatId,
    String text, {
    String clientId = '',
    List<Attachment> attachments = const [],
    bool voice = false,
  }) => _record(
    ClientMessage(
      sendChatMessage: SendChatMessage(
        chatId: chatId,
        text: text,
        clientId: clientId,
        attachments: attachments,
        voice: voice,
      ),
    ),
  );

  @override
  Future<void> stopChat(String chatId) =>
      _record(ClientMessage(stopChat: StopChat(chatId: chatId)));

  @override
  Future<void> deleteChat(String chatId) =>
      _record(ClientMessage(deleteChat: DeleteChat(chatId: chatId)));

  @override
  Future<void> renameChat(String chatId, String title) => _record(
    ClientMessage(
      renameChat: RenameChat(chatId: chatId, title: title),
    ),
  );

  @override
  Future<void> startMove(String code) =>
      _record(ClientMessage(startMove: StartMove(code: code)));

  @override
  Future<void> confirmMove() =>
      _record(ClientMessage(confirmMove: ConfirmMove()));

  @override
  Future<void> cancelMove() => _record(ClientMessage(cancelMove: CancelMove()));

  @override
  Future<void> freezeMove() => _record(ClientMessage(freezeMove: FreezeMove()));
}

/// Updates this app from another machine without touching the disk: it
/// asks the backend for the first piece, reports [steps] 100ms apart, and
/// records what it stages, replaces and discards.
class FakeUpdater extends AppUpdater {
  FakeUpdater();

  var steps = const [
    UpdateProgress(UpdateStage.preparing),
    UpdateProgress(UpdateStage.downloading, received: 12300000, size: 48000000),
    UpdateProgress(UpdateStage.waiting, received: 12300000, size: 48000000),
    UpdateProgress(UpdateStage.checking),
  ];

  /// When set, staging fails with this reason after its steps.
  String? fails;

  final replaced = <String>[];
  final discarded = <String>[];

  /// Whether the download was told the connection is relayed, as it began.
  bool? relayedAtStart;

  @override
  Future<StagedApp> stage({
    required FetchAppPiece fetch,
    required String version,
    required String bundlePath,
    ValueListenable<bool>? connected,
    ValueListenable<bool>? relayed,
    void Function(UpdateProgress progress)? onProgress,
  }) async {
    relayedAtStart = relayed?.value;
    await fetch(version, 0);
    for (final step in steps) {
      onProgress?.call(step);
      await Future<void>.delayed(const Duration(milliseconds: 100));
    }
    final reason = fails;
    if (reason != null) throw UpdateFailure(reason);
    return StagedApp(app: '$bundlePath.staged', staging: '$bundlePath.update');
  }

  @override
  Future<void> replace(StagedApp staged, {required String app}) async =>
      replaced.add('${staged.app} -> $app');

  @override
  void discard(StagedApp staged) => discarded.add(staged.app);
}

/// The app's window around a [RecordingBackend], with browser opening
/// recorded in [opened].
class Harness {
  /// The person has a name ([named]) unless the test says otherwise, so
  /// the first launch's question (NameStep) doesn't cover every test.
  Harness(
    Workspace snapshot, {
    Drafts? drafts,
    bool localBackend = true,
    bool named = true,
    this._account,
  }) : drafts = drafts ?? Drafts(MemoryDraftStorage()),
       backend = RecordingBackend(localBackend: localBackend) {
    // Whatever a test or the backend applies later gets the name too.
    if (named) {
      backend.workspace.addListener(() {
        final now = backend.workspace.workspace;
        if (now.settings.userName.isNotEmpty) return;
        if (now.isFrozen) {
          backend.workspace.apply(
            now.deepCopy()..ensureSettings().userName = 'Matt',
          );
        } else {
          // In place, so a test that changes its snapshot and applies it
          // again still sees the same object.
          now.ensureSettings().userName = 'Matt';
        }
      });
    }
    // As a Claktory that lays panels out as panes sends it: an agent's
    // open panel (Agent.open_panel) is a pane of its layout too.
    backend.workspace.addListener(() {
      final now = backend.workspace.workspace;
      if (!panelsArePanes(now)) return;
      // Only while the agent has that extension on.
      bool unlaid(Agent agent) =>
          agent.extensions.any(
            (extension) => extension.id == agent.openPanel && extension.enabled,
          ) &&
          extensionPane(layoutOf(agent), agent.openPanel) == null;
      if (!now.agents.any(unlaid)) return;
      final laid = now.isFrozen ? now.deepCopy() : now;
      for (final agent in laid.agents.where(unlaid)) {
        final root = layoutOf(agent);
        // Ids that stay the same as a test applies its snapshot again, as
        // the backend's do.
        agent.layout = isChatOnly(root)
            ? ViewNode(
                id: 'split-panel',
                split: ViewSplit(
                  axis: ViewAxis.VIEW_AXIS_ROW,
                  children: [
                    root,
                    ViewNode(
                      id: 'panel-${agent.openPanel}',
                      leaf: ViewLeaf(kind: 'extension', path: agent.openPanel),
                    ),
                  ],
                  weights: [2, 1],
                ),
              )
            : withExtension(root, agent.openPanel).root;
      }
      if (now.isFrozen) backend.workspace.apply(laid);
    });
    backend.workspace.apply(snapshot);
    this.drafts.watch(backend.workspace);
    // As the app's Claktories do (rail.dart), the window shows the
    // Claktory chosen: here the one backend connects to it instead.
    connections.addListener(() {
      final chosen = connections.current;
      if (chosen?.code != backend.target?.code) backend.connectTo(chosen);
    });
    login = LoginLauncher(
      workspace: backend.workspace,
      send: backend.startLogin,
      forwards: backend.forwards,
      open: (url) async {
        opened.add(url.toString());
        return true;
      },
    );
  }

  final RecordingBackend backend;
  final opened = <String>[];
  final page = ValueNotifier(AppPage.agent);
  late final history = AgentHistory(
    workspace: backend.workspace,
    select: (id) => backend.selectAgent(id),
  );
  late final LoginLauncher login;

  /// Which Factory shows, kept in memory as a device would keep it.
  final connectionStorage = MemoryConnectionStorage();
  final DeviceAccount? _account;
  late final connections = Connections(
    connectionStorage,
    null,
    null,
    null,
    _account,
  );

  /// The drafts kept on this device.
  final Drafts drafts;

  /// This app's build; [quits] counts how often it quit to be updated.
  String appVersion = 'dev';
  String bundlePath = '/Applications/Factory.app';
  var quits = 0;
  final updater = FakeUpdater();

  /// The phone's camera: none unless a test gives it one.
  final camera = FakeCamera();

  /// A Mac window; a phone's screen is `Size(390, 844)`.
  /// [home] in place of the whole window, to try a view on its own.
  Future<void> show(
    WidgetTester tester, {
    Size size = const Size(1200, 900),
    Widget? home,
  }) async {
    tester.view.physicalSize = size;
    tester.view.devicePixelRatio = 1;
    // The window fills the screen, so what the screen says the device is
    // (a phone's 393 points, an iPad's 744 or more) matches the window.
    tester.view.display.size = size;
    tester.view.display.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    addTearDown(tester.view.display.reset);
    await tester.pumpWidget(
      WidgetsApp(
        color: const Color(0xFF000000),
        // As the app has them (main.dart): the platform's own widgets' words.
        localizationsDelegates: PhonePlatformPolicy.current.localizations,
        builder: (context, _) => AppScope(
          backend: backend,
          login: login,
          page: page,
          appBuild: AppBuild(
            version: appVersion,
            bundlePath: bundlePath,
            quit: () => quits++,
            updater: updater,
          ),
          drafts: drafts,
          history: history,
          connections: connections,
          camera: camera,
          child: AppZoom(
            child: Stack(
              children: [
                Positioned.fill(
                  // As the app has it (main.dart): a recording away from its
                  // box or field, over everything.
                  child: VoiceBarHost(
                    child: home == null
                        ? const Shell()
                        // The window's own overlay, as the shell has one.
                        : Overlay(
                            initialEntries: [
                              OverlayEntry(builder: (_) => home),
                            ],
                          ),
                  ),
                ),
                // Windows' caption buttons, where the window draws its
                // title bar in, as main.dart has them.
                const Positioned(top: 0, right: 0, child: CaptionButtons()),
              ],
            ),
          ),
        ),
      ),
    );
    await tester.pump();
  }

  /// Replaces the workspace, as a new snapshot from the backend would.
  Future<void> apply(WidgetTester tester, Workspace snapshot) async {
    backend.workspace.apply(snapshot);
    await tester.pump();
  }

  /// The body of the last request sent.
  ClientMessage get last => backend.sent.last;

  /// The last sign-in asked for: opening Providers sends ProvidersShown
  /// after it, so it isn't always [last].
  StartLogin get lastStartLogin =>
      backend.sent.lastWhere((sent) => sent.hasStartLogin()).startLogin;
}

/// Live indicators pulse forever, so wait out the UI's own motion instead of
/// waiting for every animation to stop.
/// Opens the selected agent's settings from its header, as a click on its
/// name does.
Future<void> openAgentSettings(WidgetTester tester) async {
  await tester.tap(
    find
        .byWidgetPredicate(
          (widget) =>
              widget is Semantics &&
              widget.properties.hint == 'Opens agent settings',
        )
        .first,
  );
  await settle(tester);
}

Future<void> settle(WidgetTester tester) =>
    tester.pump(const Duration(milliseconds: 500));

/// Opens [agentId]'s panel for [extensionId] as a phone's page, as its
/// row in the ⋯ list does.
Future<void> openPhonePanel(
  WidgetTester tester,
  String agentId,
  String extensionId,
) async {
  tester
      .state<PhoneDrawerHostState>(find.byType(PhoneDrawerHost))
      .push(panelRoute(agentId, extensionId));
  await pumpFrames(tester);
}

/// Runs [total] of frames one by one, for animations that need every frame
/// (scrolls, menus); pumpAndSettle never settles while characters live.
Future<void> pumpFrames(
  WidgetTester tester, [
  Duration total = const Duration(milliseconds: 800),
]) async {
  const frame = Duration(milliseconds: 16);
  for (var elapsed = Duration.zero; elapsed < total; elapsed += frame) {
    await tester.pump(frame);
  }
}

/// Unfolds the extensions in an agent's settings ("N on · Change…"),
/// scrolling it to the middle first, clear of the form's footer.
Future<void> unfoldExtensions(WidgetTester tester) async {
  final change = find.text('Change…').last;
  unawaited(Scrollable.ensureVisible(tester.element(change), alignment: 0.5));
  await pumpFrames(tester);
  await tester.tap(change);
  await pumpFrames(tester);
}

Provider anthropic({String signedInWith = '', bool canSignOut = false}) =>
    Provider(
      id: 'anthropic',
      name: 'Anthropic',
      signedInWith: signedInWith,
      canSignOut: canSignOut,
      methods: [
        LoginMethod(id: 'oauth', label: 'Anthropic (Claude Pro/Max)'),
        LoginMethod(id: 'api_key', label: 'Anthropic API key'),
      ],
    );

/// Hovers the sidebar row of the project named [project] and clicks the "+"
/// that shows on it.
Future<void> tapProjectPlus(WidgetTester tester, String project) async {
  // Rows show hover as a mouse-driven desktop app does.
  FocusManager.instance.highlightStrategy =
      FocusHighlightStrategy.alwaysTraditional;
  addTearDown(
    () => FocusManager.instance.highlightStrategy =
        FocusHighlightStrategy.automatic,
  );
  final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
  await mouse.addPointer(location: tester.getCenter(find.text(project).first));
  await tester.pump();
  await tester.tap(askRivetButtons().last);
  await settle(tester);
  await mouse.removePointer();
}

/// Opens [label]'s page from the sidebar footer's More menu (Usage,
/// Monitors, Map, Marketplace, People, What's new).
Future<void> openFromMore(WidgetTester tester, String label) async {
  await tester.tap(find.bySemanticsLabel(RegExp(r'^More$')).first);
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 400));
  await tester.tap(find.text(label).last);
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 400));
}

/// The sidebar's "+" buttons that set something up: the Projects
/// heading's (its menu's New project… asks Rivet, [tapNewProject]), and New
/// agent in a project.
Finder askRivetButtons() => find.byWidgetPredicate(
  (widget) =>
      widget is Semantics &&
      (widget.properties.label == 'New project or group' ||
          (widget.properties.label?.startsWith('New agent in ') ?? false)),
);

/// The Projects heading's "+", then its New project…: asks Rivet, or opens
/// the form.
Future<void> tapNewProject(WidgetTester tester) async {
  await tester.tap(askRivetButtons().first);
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 400));
  await tester.tap(find.text('New project…').last);
}

/// A camera for tests: [access] is what it answers, [granting] what asking
/// for it gets; [scan] reads a code as if the camera saw it.
class FakeCamera implements Camera {
  CameraAccess state = CameraAccess.unavailable;
  bool granting = true;

  /// What it says after a refusal: denied, as an iPhone's does at once;
  /// undetermined, as Android's does after a first no.
  CameraAccess afterRefusal = CameraAccess.denied;
  var asked = 0;
  var settingsOpened = 0;
  ValueChanged<String>? _onCode;

  @override
  Future<CameraAccess> access() async => state;

  @override
  Future<bool> request() async {
    asked++;
    state = granting ? CameraAccess.granted : afterRefusal;
    return granting;
  }

  @override
  Future<void> openSettings() async => settingsOpened++;

  @override
  Widget preview(ValueChanged<String> onCode) {
    _onCode = onCode;
    return const SizedBox.expand(key: ValueKey('camera'));
  }

  void scan(String code) => _onCode?.call(code);
}

/// The scrollable of the Settings section [id] ("voice") shown beside the
/// index or as a page: open it with `backend.settingsSection`, as a link.
Finder settingsSectionScroll(String id) => find
    .descendant(
      of: find.byWidgetPredicate(
        (widget) =>
            widget.key == ValueKey('settings-section:$id') ||
            widget.key == ValueKey('settings-page:$id'),
      ),
      matching: find.byType(Scrollable),
    )
    .first;

/// Settings opened at the section holding [target] and scrolled to it,
/// looking in each section in turn as a person would ([section] first
/// when given: its id, "devices"). Settings must be showing.
Future<void> revealInSettings(
  WidgetTester tester,
  Finder target, {
  String? section,
}) async {
  // A phone's section is a page of its own, over the list.
  final pages = find.byWidgetPredicate(
    (widget) => widget is SettingsView && widget.section != null,
  );
  if (pages.evaluate().isNotEmpty) {
    await tester.scrollUntilVisible(
      target,
      200,
      scrollable: find
          .descendant(of: pages.last, matching: find.byType(Scrollable))
          .first,
    );
    await pumpFrames(tester);
    return;
  }
  final context = tester.element(find.byType(SettingsView).first);
  final backend = AppScope.of(context);
  final ids = [
    ?section,
    for (final each in settingsSectionsOf(context, backend.workspace.workspace))
      if (each.id != section) each.id,
  ];
  for (final id in ids) {
    backend.settingsSection.value = id;
    await pumpFrames(tester);
    final body = find.byWidgetPredicate(
      (widget) =>
          widget.key == ValueKey('settings-section:$id') ||
          widget.key == ValueKey('settings-page:$id'),
    );
    if (body.evaluate().isEmpty) continue;
    final scroll = settingsSectionScroll(id);
    final inSection = find.descendant(of: body, matching: target);
    // A section's rows are built as they near the screen: dragged down
    // until it's built, as far as the section goes.
    for (var drags = 0; drags < 40 && inSection.evaluate().isEmpty; drags++) {
      final position = tester.state<ScrollableState>(scroll).position;
      if (position.pixels >= position.maxScrollExtent) break;
      await tester.drag(scroll, const Offset(0, -200));
      await pumpFrames(tester);
    }
    if (inSection.evaluate().isEmpty) continue;
    await tester.ensureVisible(inSection.first);
    await pumpFrames(tester);
    return;
  }
  throw TestFailure('Not in any section of Settings: $target');
}

/// [finder] within the Settings section [id] shown (not the index's row
/// of the same words).
Finder inSettingsSection(String id, Finder finder) => find.descendant(
  of: find.byWidgetPredicate(
    (widget) =>
        widget.key == ValueKey('settings-section:$id') ||
        widget.key == ValueKey('settings-page:$id'),
  ),
  matching: finder,
);

/// Opens the Needs you page beside the conversation, as a layout that
/// already has its pane shows it: a computer's sidebar and chip open focus
/// mode instead, so tests of the page itself
/// open it directly.
Future<void> openNeedsYouPage(WidgetTester tester) async {
  AppScope.openPage(tester.element(find.byType(Shell)), AppPage.inbox);
  await settle(tester);
}

/// The panel the app opened last among [sent]: the pane a layout sent
/// added (the last panel in it), or an older Claktory's OpenPanel.
OpenPanel panelOpened(Iterable<ClientMessage> sent) {
  bool panel(ViewNode leaf) => leaf.leaf.kind == 'extension';
  final last = sent.lastWhere(
    (message) =>
        message.hasOpenPanel() ||
        (message.hasSetLayout() && leaves(message.setLayout.root).any(panel)),
  );
  if (last.hasOpenPanel()) return last.openPanel;
  return OpenPanel(
    agentId: last.setLayout.agentId,
    extensionId: leaves(last.setLayout.root).lastWhere(panel).leaf.path,
  );
}
