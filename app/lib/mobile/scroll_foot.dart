// A screen's words over its action pinned at the foot, under the thumb:
// the words scroll when they're longer than the room, and while some run
// under the foot a hairline over it says there's more, as long cards do.
import 'package:flutter/widgets.dart';

import '../identity.dart';

/// [top] scrolling, inside [padding], over [foot], with a hairline over
/// [foot] while [top] runs on under it. [center] holds [top] in the middle
/// of the room while it's shorter than it.
class ScrollAboveFoot extends StatefulWidget {
  const ScrollAboveFoot({
    super.key,
    required this.top,
    required this.foot,
    required this.padding,
    this.center = false,
  });

  final Widget top;
  final Widget foot;
  final EdgeInsets padding;
  final bool center;

  @override
  State<ScrollAboveFoot> createState() => _ScrollAboveFootState();
}

class _ScrollAboveFootState extends State<ScrollAboveFoot> {
  var _more = false;

  bool _follow(ScrollMetrics metrics) {
    final more = metrics.extentAfter > 0.5;
    if (more != _more) setState(() => _more = more);
    return false;
  }

  @override
  Widget build(BuildContext context) {
    final palette = Palette.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Expanded(
          child: NotificationListener<ScrollMetricsNotification>(
            onNotification: (notification) =>
                notification.depth == 0 && _follow(notification.metrics),
            child: NotificationListener<ScrollUpdateNotification>(
              onNotification: (notification) =>
                  notification.depth == 0 && _follow(notification.metrics),
              child: LayoutBuilder(
                builder: (context, box) => SingleChildScrollView(
                  padding: widget.padding,
                  child: widget.center
                      ? ConstrainedBox(
                          constraints: BoxConstraints(
                            minHeight: (box.maxHeight - widget.padding.vertical)
                                .clamp(0, double.infinity),
                          ),
                          child: Center(child: widget.top),
                        )
                      : widget.top,
                ),
              ),
            ),
          ),
        ),
        Container(
          key: const ValueKey('foot-hairline'),
          height: 1,
          color: _more ? palette.hairline : const Color(0x00000000),
        ),
        widget.foot,
      ],
    );
  }
}
