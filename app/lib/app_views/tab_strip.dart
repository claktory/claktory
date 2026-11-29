import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../identity.dart';

/// Tabs' titles on one line, scrolling sideways when they don't fit (a
/// phone, a large text size): the chosen one kept in sight, and an edge with
/// more beyond it fading out.
class TabStrip extends StatefulWidget {
  const TabStrip({
    super.key,
    required this.count,
    required this.chosen,
    required this.pill,
  });

  final int count;
  final int chosen;
  final Widget Function(int index) pill;

  @override
  State<TabStrip> createState() => _TabStripState();
}

class _TabStripState extends State<TabStrip> {
  final _scroll = ScrollController();
  late List<GlobalKey> _keys = _make(widget.count);

  static List<GlobalKey> _make(int count) => [
    for (var i = 0; i < count; i++) GlobalKey(),
  ];

  @override
  void initState() {
    super.initState();
    _scroll.addListener(_edges);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _show(animate: false);
      _edges();
    });
  }

  @override
  void didUpdateWidget(TabStrip old) {
    super.didUpdateWidget(old);
    if (widget.count != old.count) _keys = _make(widget.count);
    if (widget.chosen != old.chosen || widget.count != old.count) {
      WidgetsBinding.instance.addPostFrameCallback((_) => _show());
    }
  }

  @override
  void dispose() {
    _scroll.dispose();
    super.dispose();
  }

  void _show({bool animate = true}) {
    if (!mounted || widget.chosen >= _keys.length) return;
    final pill = _keys[widget.chosen].currentContext;
    if (pill == null) return;
    Scrollable.ensureVisible(
      pill,
      alignment: 0.5,
      alignmentPolicy: ScrollPositionAlignmentPolicy.explicit,
      duration: animate ? Motion.base : Duration.zero,
      curve: Curves.easeOut,
    );
  }

  var _before = false;
  var _after = false;

  void _edges() {
    if (!mounted || !_scroll.hasClients) return;
    final position = _scroll.position;
    final before = position.pixels > 0.5;
    final after = position.pixels < position.maxScrollExtent - 0.5;
    if (before != _before || after != _after) {
      setState(() {
        _before = before;
        _after = after;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    const fade = 24.0;
    // Always the same widgets around the strip, faded or not, so it keeps
    // its scroll.
    final strip = NotificationListener<ScrollMetricsNotification>(
      onNotification: (_) {
        WidgetsBinding.instance.addPostFrameCallback((_) => _edges());
        return false;
      },
      child: SingleChildScrollView(
        controller: _scroll,
        scrollDirection: Axis.horizontal,
        child: Row(
          spacing: Space.xs,
          children: [
            for (var i = 0; i < widget.count; i++)
              KeyedSubtree(key: _keys[i], child: widget.pill(i)),
          ],
        ),
      ),
    );
    return LayoutBuilder(
      builder: (context, box) {
        final width = box.maxWidth;
        final edge = (fade / width).clamp(0.0, 0.5);
        return ShaderMask(
          blendMode: BlendMode.dstIn,
          shaderCallback: (rect) => LinearGradient(
            colors: [
              Color(_before ? 0x00FFFFFF : 0xFFFFFFFF),
              const Color(0xFFFFFFFF),
              const Color(0xFFFFFFFF),
              Color(_after ? 0x00FFFFFF : 0xFFFFFFFF),
            ],
            stops: [0, edge, 1 - edge, 1],
          ).createShader(rect),
          child: strip,
        );
      },
    );
  }
}

/// ⌘⇧] and ⌘⇧[: the next and previous tab of the app view's Tabs drawn
/// last, wherever focus is, as a browser's tabs. Tabs register while
/// they're shown; [step] is for a menu that lists the keys (the iPad's).
abstract final class AppTabsKeys {
  static final _steppers = <Object, void Function(int by)>{};
  static var _listening = false;

  /// Whether there are tabs to step through.
  static final available = ValueNotifier<bool>(false);

  /// Moves [by] tabs (1 next, -1 previous); false with no tabs shown.
  static bool step(int by) {
    if (_steppers.isEmpty) return false;
    _steppers.values.last(by);
    return true;
  }

  static void add(Object owner, void Function(int by) step) {
    _steppers.remove(owner);
    _steppers[owner] = step;
    available.value = true;
    if (!_listening) {
      HardwareKeyboard.instance.addHandler(_key);
      _listening = true;
    }
  }

  static void remove(Object owner) {
    if (_steppers.remove(owner) == null) return;
    available.value = _steppers.isNotEmpty;
    if (_steppers.isEmpty && _listening) {
      HardwareKeyboard.instance.removeHandler(_key);
      _listening = false;
    }
  }

  static bool _key(KeyEvent event) {
    if (event is! KeyDownEvent && event is! KeyRepeatEvent) return false;
    final keyboard = HardwareKeyboard.instance;
    if (!keyboard.isMetaPressed ||
        !keyboard.isShiftPressed ||
        keyboard.isControlPressed ||
        keyboard.isAltPressed) {
      return false;
    }
    return switch (event.physicalKey) {
      PhysicalKeyboardKey.bracketRight => step(1),
      PhysicalKeyboardKey.bracketLeft => step(-1),
      _ => false,
    };
  }
}
