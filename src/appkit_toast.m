// All entry points and callbacks run on the main thread.
#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>

typedef void (*MDNCallback)(const void *, int);
enum { MDNOpen = 1, MDNClose, MDNExpand, MDNEnter, MDNLeave, MDNMore };

// Task progress and the lifetime hint have separate visual and accessibility semantics.
@interface MDNBar : NSView
@property(nonatomic) BOOL task;
@property(nonatomic, strong) CALayer *fill;
@end

@implementation MDNBar
- (instancetype)initWithFrame:(NSRect)frame {
    self = [super initWithFrame:frame];
    if (!self) return nil;
    self.wantsLayer = YES;
    _fill = [CALayer layer];
    _fill.anchorPoint = CGPointZero;
    [self.layer addSublayer:_fill];
    return self;
}

- (void)setFraction:(double)value remaining:(double)seconds {
    [_fill removeAnimationForKey:@"countdown"];
    self.hidden = value < 0;
    if (self.hidden) return;
    if (_task) [self setAccessibilityValue:@(value)];
    CGFloat h = NSHeight(self.bounds);
    CGFloat width = NSWidth(self.bounds) * MAX(0, MIN(value, 1));
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    self.layer.cornerRadius = _fill.cornerRadius = h / 2;
    [self.effectiveAppearance performAsCurrentDrawingAppearance:^{
        self.layer.backgroundColor = [NSColor.labelColor colorWithAlphaComponent:0.11].CGColor;
        self.fill.backgroundColor = (self.task ? NSColor.controlAccentColor :
            [NSColor.labelColor colorWithAlphaComponent:0.32]).CGColor;
    }];
    _fill.bounds = CGRectMake(0, 0, seconds > 0 ? 0 : width, h);
    if (seconds > 0) {
        CABasicAnimation *animation = [CABasicAnimation animationWithKeyPath:@"bounds.size.width"];
        animation.fromValue = @(width);
        animation.toValue = @0;
        animation.duration = seconds;
        animation.timingFunction = [CAMediaTimingFunction functionWithName:kCAMediaTimingFunctionLinear];
        [_fill addAnimation:animation forKey:@"countdown"];
    }
    [CATransaction commit];
}
@end

@interface MDNToastView : NSView
@property(nonatomic) MDNCallback callback;
@property(nonatomic) const void *context;
@property(nonatomic) BOOL hovered, allowClose, allowMore, prominent, vertical, bottom;
@property(nonatomic) NSRect anchor;
@property(nonatomic) CGFloat travel;
@property(nonatomic, strong) NSView *surface;
@property(nonatomic, strong) NSTextField *titleLabel, *detail, *message, *percent;
@property(nonatomic, strong) NSButton *open, *close, *expand, *more;
@property(nonatomic, strong) MDNBar *meter;
@property(nonatomic, strong) NSMutableArray<NSButton *> *controls;
@property(nonatomic, strong) NSScreen *target;
@property(nonatomic) BOOL follow;
@end

@implementation MDNToastView
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }

- (NSTextField *)label:(NSFont *)font color:(NSColor *)color {
    NSTextField *label = [NSTextField labelWithString:@""];
    label.font = font;
    label.textColor = color;
    label.lineBreakMode = NSLineBreakByTruncatingTail;
    [_surface addSubview:label];
    return label;
}

- (NSButton *)button:(NSInteger)tag {
    NSButton *button = [NSButton buttonWithTitle:@"" target:self action:@selector(pressed:)];
    button.bordered = NO;
    button.tag = tag;
    button.font = [NSFont systemFontOfSize:12 weight:NSFontWeightMedium];
    button.contentTintColor = NSColor.labelColor;
    [_surface addSubview:button];
    return button;
}

- (instancetype)initWithFrame:(NSRect)frame {
    self = [super initWithFrame:frame];
    if (!self) return nil;
    self.wantsLayer = YES;
    NSView *material;
#if __MAC_OS_X_VERSION_MAX_ALLOWED >= 260000
    if (@available(macOS 26.0, *)) {
        NSGlassEffectView *glass = [[NSGlassEffectView alloc] initWithFrame:self.bounds];
        glass.cornerRadius = 18;
        _surface = [[NSView alloc] initWithFrame:self.bounds];
        glass.contentView = _surface;
        material = glass;
    } else
#endif
    {
        NSVisualEffectView *effect = [[NSVisualEffectView alloc] initWithFrame:self.bounds];
        effect.material = NSVisualEffectMaterialPopover;
        effect.state = NSVisualEffectStateActive;
        effect.blendingMode = NSVisualEffectBlendingModeBehindWindow;
        effect.wantsLayer = YES;
        effect.layer.cornerRadius = 18;
        effect.layer.cornerCurve = kCACornerCurveContinuous;
        effect.layer.masksToBounds = YES;
        effect.layer.borderColor = [NSColor colorWithWhite:0.6 alpha:0.24].CGColor;
        effect.layer.borderWidth = 0.5;
        material = _surface = effect;
    }
    material.autoresizingMask = _surface.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    [self addSubview:material];
    _titleLabel = [self label:[NSFont systemFontOfSize:14 weight:NSFontWeightSemibold]
                        color:NSColor.labelColor];
    _titleLabel.cell.wraps = YES;
    _titleLabel.cell.truncatesLastVisibleLine = YES;
    _titleLabel.maximumNumberOfLines = 2;
    _detail = [self label:[NSFont monospacedDigitSystemFontOfSize:12 weight:NSFontWeightRegular] color:NSColor.labelColor];
    _percent = [self label:[NSFont monospacedDigitSystemFontOfSize:12 weight:NSFontWeightMedium]
                     color:NSColor.labelColor];
    _detail.alphaValue = 0.68;
    _percent.alphaValue = 0.84;
    _percent.alignment = NSTextAlignmentRight;
    _message = [self label:[NSFont systemFontOfSize:13] color:NSColor.labelColor];
    _message.alphaValue = 0.84;
    _message.cell.wraps = YES;
    _message.cell.truncatesLastVisibleLine = YES;
    _meter = [[MDNBar alloc] init];
    _meter.hidden = YES;
    [_meter setAccessibilityRole:NSAccessibilityProgressIndicatorRole];
    [_meter setAccessibilityLabel:@"任务进度"];
    [_meter setAccessibilityMinValue:@0];
    [_meter setAccessibilityMaxValue:@1];
    [_surface addSubview:_meter];
    _open = [self button:MDNOpen];
    _expand = [self button:MDNExpand];
    _expand.wantsLayer = YES;
    _expand.layer.cornerRadius = 12;
    _expand.layer.backgroundColor = [NSColor colorWithWhite:0.55 alpha:0.18].CGColor;
    _expand.font = [NSFont systemFontOfSize:12 weight:NSFontWeightMedium];
    _more = [self button:MDNMore];
    _more.alphaValue = 0.76;
    [_more setAccessibilityLabel:@"更多操作"];
    _controls = [NSMutableArray array];
    _close = [self button:MDNClose];
    _close.title = @"关闭";
    _close.alphaValue = 0.76;
    [_close setAccessibilityLabel:@"关闭通知"];
    [self addTrackingArea:[[NSTrackingArea alloc]
        initWithRect:NSZeroRect
        options:NSTrackingMouseEnteredAndExited | NSTrackingActiveAlways | NSTrackingInVisibleRect
        owner:self userInfo:nil]];
    return self;
}

- (void)pressed:(NSButton *)sender {
    if (_callback) _callback(_context, (int)sender.tag);
    else [self hide];
}

- (void)mouseEntered:(NSEvent *)event {
    if (!_hovered && _callback && self.window.visible) _callback(_context, MDNEnter);
    _hovered = YES;
    [self layoutCard];
}

- (void)mouseExited:(NSEvent *)event {
    if (_hovered && _callback) _callback(_context, MDNLeave);
    _hovered = NO;
    [self layoutCard];
}

- (void)hide {
    [NSObject cancelPreviousPerformRequestsWithTarget:self];
    [self.layer removeAllAnimations];
    [self.window orderOut:nil];
    _hovered = NO;
    _target = nil;
    _titleLabel.stringValue = _message.stringValue = _detail.stringValue = _percent.stringValue = @"";
    [_meter setFraction:-1 remaining:0];
    [self setButtons:@[]];
    [_open setAccessibilityLabel:@""];
}

- (NSString *)slidePath {
    return _vertical ? @"transform.translation.y" : @"transform.translation.x";
}

- (void)dismiss {
    if (!self.window.visible || NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion) {
        [self hide];
        return;
    }
    self.window.ignoresMouseEvents = YES;
    _hovered = NO;
    _target = nil;
    CALayer *current = self.layer.presentationLayer ?: self.layer;
    CABasicAnimation *slide = [CABasicAnimation animationWithKeyPath:self.slidePath];
    slide.fromValue = [current valueForKeyPath:self.slidePath];
    slide.toValue = @(_travel);
    CABasicAnimation *fade = [CABasicAnimation animationWithKeyPath:@"opacity"];
    fade.fromValue = @(current.opacity);
    fade.toValue = @0;
    CAAnimationGroup *exit = [CAAnimationGroup animation];
    exit.animations = @[slide, fade];
    exit.duration = slide.duration = fade.duration = 0.167;
    exit.timingFunction = [CAMediaTimingFunction functionWithName:kCAMediaTimingFunctionEaseIn];
    exit.fillMode = kCAFillModeForwards;
    exit.removedOnCompletion = NO;
    [self.layer removeAllAnimations];
    [self.layer addAnimation:exit forKey:@"dismiss"];
    [self performSelector:@selector(hide) withObject:nil afterDelay:exit.duration];
}

- (void)setButtons:(NSArray<NSArray *> *)buttons {
    while (_controls.count > buttons.count) {
        [_controls.lastObject removeFromSuperview];
        [_controls removeLastObject];
    }
    for (NSUInteger i = 0; i < buttons.count; i++) {
        if (_controls.count == i) {
            NSButton *button = [self button:0];
            button.wantsLayer = YES;
            button.layer.backgroundColor = [NSColor colorWithWhite:0.55 alpha:0.15].CGColor;
            button.layer.cornerRadius = 8;
            [_controls addObject:button];
        }
        NSButton *button = _controls[i];
        button.tag = [buttons[i][0] integerValue];
        button.title = buttons[i][1];
    }
}

// Keep the title and message full-width. The footer owns all secondary text and controls.
- (void)layoutCard {
    if (!_target) return;
    CGFloat w = NSWidth(_anchor);
    CGFloat inset = w < 220 ? 12 : 16;
    CGFloat textWidth = w - 2 * inset;
    BOOL reveal = _hovered || _controls.count || NSWorkspace.sharedWorkspace.voiceOverEnabled;
    _close.hidden = !_allowClose || !reveal;
    _more.hidden = !_allowMore || !reveal;
    _expand.hidden = !_callback || (!_prominent && (!reveal || !_expand.title.length));
    _meter.alphaValue = _meter.task || reveal ? 1 : 0;
    _detail.hidden = !_detail.stringValue.length;

    CGFloat bodyHeight = _message.stringValue.length ?
        MIN(ceil([_message.cell cellSizeForBounds:NSMakeRect(0, 0, textWidth, 10000)].height),
            _message.maximumNumberOfLines * 18.) : 0;
    CGFloat titleHeight = MAX(20, MIN(40, ceil([_titleLabel.cell
        cellSizeForBounds:NSMakeRect(0, 0, textWidth, 10000)].height)));
    CGFloat primaryHeight = titleHeight + (bodyHeight ? 4 + bodyHeight : 0);
    CGFloat secondaryWidth = w < 220 ? 32 : 38;
    CGFloat secondarySpace = (_more.hidden ? 0 : secondaryWidth + 4) + (_close.hidden ? 0 : secondaryWidth + 4);
    CGFloat expandWidth = MIN(MAX(52, ceil(_expand.intrinsicContentSize.width) + 20), textWidth - secondarySpace);
    CGFloat actions = (_expand.hidden ? 0 : expandWidth + 4) + secondarySpace;
    CGFloat percentWidth = _percent.hidden ? 0 : 44;
    BOOL hasInfo = !_detail.hidden || !_percent.hidden;
    BOOL split = actions && hasInfo && textWidth - actions - percentWidth < 92;
    CGFloat footerHeight = hasInfo || actions ? 30 : 0;
    if (split) footerHeight += 24;
    CGFloat cardHeight = 26 + primaryHeight + footerHeight + (_meter.task ? 10 : 0);
    NSUInteger columns = w >= 330 && _controls.count >= 3 ? 3 : w >= 248 ? 2 : 1;
    NSUInteger rows = (_controls.count + columns - 1) / columns;
    CGFloat menuHeight = rows ? rows * 34 + 8 : 0;
    CGFloat h = cardHeight + menuHeight;
    NSRect frame = NSMakeRect(NSMinX(_anchor), NSMinY(_anchor) - (_bottom ? 0 : h), w, h);
    if (!NSEqualRects(frame, self.window.frame)) [self.window setFrame:frame display:NO];

    CGFloat base = _bottom ? 0 : menuHeight;
    CGFloat top = base + cardHeight;
    _open.frame = NSMakeRect(0, base, w, cardHeight);
    _titleLabel.frame = NSMakeRect(inset, top - 13 - titleHeight, textWidth, titleHeight);
    _message.frame = NSMakeRect(inset, top - 13 - primaryHeight, textWidth, bodyHeight);
    CGFloat footerY = base + 11 + (_meter.task ? 10 : 0);
    CGFloat right = w - inset;
    for (NSButton *button in @[_expand, _close, _more]) {
        if (button.hidden) continue;
        CGFloat width = button == _expand ? expandWidth : secondaryWidth;
        right -= width;
        button.frame = NSMakeRect(right, footerY, width, 24);
        right -= 4;
    }
    CGFloat infoY = footerY + 3 + (split ? 24 : 0);
    if (split) right = w - inset;
    _detail.frame = NSMakeRect(inset, infoY, MAX(0, right - inset - percentWidth), 18);
    _percent.frame = NSMakeRect(right - 40, infoY, 40, 18);
    _meter.frame = _meter.task ? NSMakeRect(inset, base + 13, textWidth, 4) :
        NSMakeRect(inset, base + 5, textWidth, 2);

    // Grow the menu away from the anchor so its toggle stays under the pointer.
    CGFloat menuTop = _bottom ? h - 12 : menuHeight - 2;
    for (NSUInteger i = 0; i < _controls.count; i++) {
        NSUInteger row = i / columns;
        NSUInteger cells = MIN(columns, _controls.count - row * columns);
        CGFloat step = (w - 2 * inset + 6) / cells;
        _controls[i].frame = NSMakeRect(inset + (i % columns) * step, menuTop - 28 - row * 34, step - 6, 28);
    }
}

- (void)show:(NSDictionary *)data {
    NSWindow *panel = self.window;
    if (panel.ignoresMouseEvents) {
        [NSObject cancelPreviousPerformRequestsWithTarget:self];
        [self.layer removeAnimationForKey:@"dismiss"];
        panel.ignoresMouseEvents = NO;
    }
    BOOL follow = [data[@"follow"] boolValue];
    if (!_target || follow != _follow || ![NSScreen.screens containsObject:_target]) {
        _follow = follow;
        _target = NSScreen.screens.firstObject;
        if (follow) {
            for (NSScreen *screen in NSScreen.screens) {
                if (NSPointInRect(NSEvent.mouseLocation, screen.frame)) {
                    _target = screen;
                    break;
                }
            }
        }
    }
    NSRect screen = _target.visibleFrame;
    CGFloat margin = [data[@"margin"] doubleValue];
    CGFloat w = MIN([data[@"width"] doubleValue], NSWidth(screen) - 2 * margin);
    CGFloat x = NSMinX(screen) + margin + [data[@"x"] doubleValue] * (NSWidth(screen) - w - 2 * margin);
    BOOL bottom = [data[@"bottom"] boolValue];
    _titleLabel.stringValue = data[@"title"];
    _message.stringValue = data[@"body"];
    _detail.stringValue = data[@"detail"];
    _expand.title = data[@"expand"];
    _prominent = [data[@"prominent"] boolValue];
    _allowClose = [data[@"close"] boolValue];
    _allowMore = [data[@"more"] boolValue];
    [self setButtons:data[@"buttons"]];
    _more.title = _controls.count ? @"返回" : @"更多";
    [_more setAccessibilityLabel:_controls.count ? @"收起操作" : @"更多操作"];
    [_open setAccessibilityLabel:data[@"openLabel"] ?: @"展开通知"];
    _meter.task = [data[@"taskProgress"] boolValue];
    [_meter setAccessibilityElement:_meter.task];
    [_meter setFraction:-1 remaining:0];
    _percent.stringValue = data[@"percent"] ?: @"";
    _percent.hidden = !_percent.stringValue.length;
    _message.maximumNumberOfLines = MAX(1, [data[@"lines"] integerValue]);
    _bottom = bottom;
    CGFloat gap = bottom ? margin : [data[@"topGap"] doubleValue];
    CGFloat y = bottom ? NSMinY(screen) + gap : NSMaxY(screen) - gap;
    _anchor = NSMakeRect(round(x), round(y), w, 0);
    [self layoutCard];
    _vertical = [data[@"x"] doubleValue] == 0.5;
    _travel = _vertical ? (bottom ? -1 : 1) * (NSHeight(panel.frame) + gap) :
        ([data[@"x"] doubleValue] == 0 ? -1 : 1) * (w + margin);
    BOOL entering = [data[@"enter"] boolValue];
    if ([data[@"hidden"] boolValue] || [data[@"reduce"] boolValue] ||
        ([data[@"replace"] boolValue] && !entering)) {
        [self.layer removeAllAnimations];
    } else if (entering) {
        CABasicAnimation *slide = [CABasicAnimation animationWithKeyPath:self.slidePath];
        slide.fromValue = @(_travel);
        slide.toValue = @0;
        slide.duration = 0.42;
        slide.timingFunction = [CAMediaTimingFunction functionWithControlPoints:0.2 :0.8 :0.25 :1];
        [self.layer addAnimation:slide forKey:@"slide"];
        CABasicAnimation *fade = [CABasicAnimation animationWithKeyPath:@"opacity"];
        fade.fromValue = @0;
        fade.toValue = @1;
        fade.duration = 0.15;
        [self.layer addAnimation:fade forKey:@"appear"];
    }
    if (!panel.visible) [panel orderFrontRegardless];
    if (!_callback) [self performSelector:@selector(hide) withObject:nil afterDelay:5];
}
@end

void *mdn_panel_create(MDNCallback callback, const void *context) {
    NSPanel *panel = [[NSPanel alloc] initWithContentRect:NSMakeRect(0, 0, 343, 59)
        styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    panel.releasedWhenClosed = NO;
    panel.opaque = NO;
    panel.backgroundColor = NSColor.clearColor;
    panel.hidesOnDeactivate = NO;
    panel.hasShadow = YES;
    panel.level = NSStatusWindowLevel;
    panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
        NSWindowCollectionBehaviorFullScreenAuxiliary | NSWindowCollectionBehaviorIgnoresCycle;
    MDNToastView *view = [[MDNToastView alloc] initWithFrame:panel.contentView.bounds];
    view.callback = callback;
    view.context = context;
    panel.contentView = view;
    return (__bridge_retained void *)panel;
}

void mdn_panel_show(void *handle, const void *bytes, size_t len) {
    NSPanel *panel = (__bridge NSPanel *)handle;
    NSData *data = [NSData dataWithBytesNoCopy:(void *)bytes length:len freeWhenDone:NO];
    NSDictionary *payload = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
    [(MDNToastView *)panel.contentView show:payload];
}

void mdn_panel_progress(void *handle, double value, double seconds) {
    NSPanel *panel = (__bridge NSPanel *)handle;
    [[(MDNToastView *)panel.contentView meter] setFraction:value remaining:seconds];
}

void mdn_panel_hide(void *handle, bool immediate) {
    NSPanel *panel = (__bridge NSPanel *)handle;
    MDNToastView *view = (MDNToastView *)panel.contentView;
    if (immediate) [view hide];
    else [view dismiss];
}

void mdn_panel_destroy(void *handle) {
    NSPanel *panel = (__bridge_transfer NSPanel *)handle;
    MDNToastView *view = (MDNToastView *)panel.contentView;
    view.callback = NULL;
    [view hide];
    [panel close];
}
