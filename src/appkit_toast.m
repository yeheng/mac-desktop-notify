// All entry points and callbacks run on the main thread.
#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>

typedef void (*MDNCallback)(const void *, int, const void *, size_t);
enum { MDNOpen = 1, MDNClose, MDNExpand, MDNEnter, MDNLeave, MDNMore, MDNHistory = 10, MDNConfirm = 50 };

// Task progress and the lifetime hint have separate visual and accessibility semantics.
@interface MDNBar : NSView
@property(nonatomic) BOOL task;
@property(nonatomic, strong) NSColor *accent;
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
        self.fill.backgroundColor = (self.task ? (self.accent ?: NSColor.controlAccentColor) :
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

@interface MDNIslandPanel : NSPanel
@end
@implementation MDNIslandPanel
- (BOOL)canBecomeKeyWindow { return YES; }
@end

@interface MDNToastView : NSView
@property(nonatomic) MDNCallback callback;
@property(nonatomic) const void *context;
@property(nonatomic) BOOL hovered, allowClose, allowMore, prominent, vertical, bottom;
@property(nonatomic) NSRect anchor;
@property(nonatomic) CGFloat travel;
@property(nonatomic, strong) NSView *surface;
@property(nonatomic, strong) NSTextField *titleLabel, *detail, *message, *percent;
@property(nonatomic, strong) NSButton *open, *close, *expand, *more, *history;
@property(nonatomic) BOOL page, allowHistory, form;
@property(nonatomic, strong) NSTextField *comment, *commentLabel;
@property(nonatomic, copy) NSString *draft;
@property(nonatomic, strong) MDNBar *meter;
@property(nonatomic, strong) NSMutableArray<NSButton *> *controls;
@property(nonatomic, strong) NSScreen *target;
@property(nonatomic) BOOL follow;
@property(nonatomic) BOOL island, reduce, canCompact, settled, compact, collapsing;
@property(nonatomic) CGFloat notchWidth, barHeight;
@property(nonatomic, strong) NSTextField *source;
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

- (instancetype)initWithFrame:(NSRect)frame island:(BOOL)island {
    self = [super initWithFrame:frame];
    if (!self) return nil;
    _island = island;
    self.wantsLayer = YES;
    NSView *material;
    if (island) {
        self.appearance = [NSAppearance appearanceNamed:NSAppearanceNameDarkAqua];
        self.layer.backgroundColor = NSColor.blackColor.CGColor;

        material = _surface = [[NSView alloc] initWithFrame:self.bounds];
        _surface.wantsLayer = YES;
    } else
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
    if (island) {
        _meter.accent = [NSColor colorWithSRGBRed:0.33 green:0.90 blue:0.78 alpha:1];
        _source = [self label:[NSFont systemFontOfSize:12 weight:NSFontWeightMedium] color:NSColor.secondaryLabelColor];
        _percent.alphaValue = 1;
        _history = [self button:MDNHistory];
        _history.title = @"历史";
        _history.hidden = YES;
    }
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
    if (_callback) {
        NSData *text = [_comment.stringValue dataUsingEncoding:NSUTF8StringEncoding];
        _callback(_context, (int)sender.tag, text.bytes, text.length);
    }
    else [self hide];
}

- (void)mouseEntered:(NSEvent *)event {
    if (!_hovered && _callback && self.window.visible) _callback(_context, MDNEnter, NULL, 0);
    _hovered = YES;
    [self updateHover];
}

- (void)mouseExited:(NSEvent *)event {
    if (_hovered && _callback) _callback(_context, MDNLeave, NULL, 0);
    _hovered = NO;
    [self updateHover];
}

- (void)updateHover {
    [NSObject cancelPreviousPerformRequestsWithTarget:self selector:@selector(layoutCard) object:nil];
    if (_settled && !_reduce && !_collapsing)
        [self performSelector:@selector(layoutCard) withObject:nil afterDelay:_hovered ? 0.15 : 0.2];
    else [self layoutCard];
}

- (void)hide {
    [NSObject cancelPreviousPerformRequestsWithTarget:self];
    [self.layer removeAllAnimations];
    [self resetIsland];
    [self.window orderOut:nil];
    _hovered = NO;
    _target = nil;
    _source.stringValue = @"";
    _titleLabel.stringValue = _message.stringValue = _detail.stringValue = _percent.stringValue = @"";
    [_meter setFraction:-1 remaining:0];
    [self setButtons:@[]];
    self.draft = nil;
    [_open setAccessibilityLabel:@""];
}

- (NSString *)slidePath {
    return _vertical ? @"transform.translation.y" : @"transform.translation.x";
}

- (void)dismiss {
    if (!self.window.visible || _reduce || NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion) {
        [self hide];
        return;
    }
    self.window.ignoresMouseEvents = YES;
    _hovered = NO;
    _target = nil;
    CALayer *current = self.layer.presentationLayer ?: self.layer;
    CABasicAnimation *slide = [CABasicAnimation animationWithKeyPath:self.slidePath];
    slide.fromValue = [current valueForKeyPath:self.slidePath];
    slide.toValue = _island ? @0 : @(_travel);
    CABasicAnimation *fade = [CABasicAnimation animationWithKeyPath:@"opacity"];
    fade.fromValue = @(current.opacity);
    fade.toValue = @0;
    CAAnimationGroup *exit = [CAAnimationGroup animation];
    exit.animations = @[slide, fade];
    exit.duration = slide.duration = fade.duration = _island ? 0.25 : 0.167;
    exit.timingFunction = [CAMediaTimingFunction functionWithName:kCAMediaTimingFunctionEaseIn];
    exit.fillMode = kCAFillModeForwards;
    exit.removedOnCompletion = NO;
    [self.layer removeAllAnimations];
    if (_island) {
        [self resetIsland];
        [self morphFrom:self.bounds.size to:self.cameraSize duration:exit.duration];
    }
    [self.layer addAnimation:exit forKey:@"dismiss"];
    [self performSelector:@selector(hide) withObject:nil afterDelay:exit.duration];
}

- (void)setDraft:(NSString *)draft {
    if (_draft == draft || [_draft isEqualToString:draft]) return;
    _draft = [draft copy];
    [_commentLabel removeFromSuperview];
    _commentLabel = nil;
    [_comment removeFromSuperview];
    _comment = nil;
    if (draft) {
        _comment = [NSTextField textFieldWithString:@""];
        _commentLabel = [self label:[NSFont systemFontOfSize:13] color:NSColor.labelColor];
        _commentLabel.stringValue = @"批注";
        _comment.placeholderString = @"选填";
        _comment.bezelStyle = NSTextFieldRoundedBezel;
        _comment.font = [NSFont systemFontOfSize:13];
        [_comment setAccessibilityLabel:@"批注"];
        [_surface addSubview:_comment];
    } else {
        [self.window resignKeyWindow];
    }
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

            button.layer.cornerRadius = 8;
            [_controls addObject:button];
        }
        NSButton *button = _controls[i];
        button.tag = [buttons[i][0] integerValue];
        button.layer.backgroundColor = [NSColor colorWithWhite:0.55 alpha:0.15].CGColor;
        button.layer.borderWidth = 0;
        button.enabled = YES;
        button.keyEquivalent = @"";
        button.font = [NSFont systemFontOfSize:_form ? 13 : 12 weight:NSFontWeightMedium];
        [button setAccessibilitySelected:NO];
        button.title = buttons[i][1];
        button.toolTip = button.title;
        button.lineBreakMode = NSLineBreakByTruncatingTail;
        button.alignment = _page && !_form ? NSTextAlignmentLeft : NSTextAlignmentCenter;
        if (_page && !_form) {
            button.title = [@"   " stringByAppendingString:button.title];
            [button setAccessibilityLabel:button.toolTip];
        } else {
            [button setAccessibilityLabel:nil];
        }
    }
}

// Both states use the same four curves so Core Animation can interpolate the camera shoulders.
- (CGPathRef)islandPath:(NSSize)size CF_RETURNS_RETAINED {
    CGFloat top = NSHeight(self.bounds), bottom = top - size.height;
    CGFloat shoulder = _notchWidth ? MIN(18, size.height * 0.18) : 0;
    CGFloat left = (NSWidth(self.bounds) - size.width) / 2 + shoulder;
    CGFloat right = NSWidth(self.bounds) - left;
    CGFloat r = MIN(32, size.height / 2);
    CGMutablePathRef path = CGPathCreateMutable();
    CGPathMoveToPoint(path, NULL, left - shoulder, top);
    CGPathAddCurveToPoint(path, NULL, left - shoulder * .4, top, left, top - shoulder * .4, left, top - shoulder);
    CGPathAddLineToPoint(path, NULL, left, bottom + r);
    CGPathAddCurveToPoint(path, NULL, left, bottom + r * .4, left + r * .4, bottom, left + r, bottom);
    CGPathAddLineToPoint(path, NULL, right - r, bottom);
    CGPathAddCurveToPoint(path, NULL, right - r * .4, bottom, right, bottom + r * .4, right, bottom + r);
    CGPathAddLineToPoint(path, NULL, right, top - shoulder);
    CGPathAddCurveToPoint(path, NULL, right, top - shoulder * .4, right + shoulder * .4, top, right + shoulder, top);
    CGPathCloseSubpath(path);
    return path;
}

- (NSSize)cameraSize {
    return _notchWidth ? NSMakeSize(_notchWidth + 2, _barHeight) : NSMakeSize(128, 4);
}

- (void)morphFrom:(NSSize)from to:(NSSize)to duration:(double)duration {
    CAShapeLayer *mask = [CAShapeLayer layer];
    mask.frame = self.bounds;
    mask.contentsScale = self.window.backingScaleFactor;
    CGPathRef path = [self islandPath:to];
    mask.path = path;
    CGPathRelease(path);
    self.layer.mask = mask;
    if (!duration) return;
    BOOL opening = from.width < to.width;
    CABasicAnimation *shape;
    if (opening) {
        CASpringAnimation *spring = [CASpringAnimation animationWithKeyPath:@"path"];
        spring.stiffness = 225;
        spring.damping = 24;
        shape = spring;
    } else {
        shape = [CABasicAnimation animationWithKeyPath:@"path"];
        shape.timingFunction = [CAMediaTimingFunction functionWithName:kCAMediaTimingFunctionEaseInEaseOut];
    }
    shape.fromValue = CFBridgingRelease([self islandPath:from]);
    shape.toValue = (__bridge id)mask.path;
    shape.duration = duration;
    [mask addAnimation:shape forKey:@"shape"];
    CABasicAnimation *ink = [CABasicAnimation animationWithKeyPath:@"opacity"];
    ink.fromValue = @(!opening);
    ink.toValue = @(opening);
    ink.duration = opening ? 0.18 : 0.14;
    if (opening) ink.beginTime = CACurrentMediaTime() + 0.10;
    ink.fillMode = kCAFillModeBoth;
    ink.removedOnCompletion = opening;
    [_surface.layer addAnimation:ink forKey:@"ink"];
}

- (void)stopMorph {
    [NSObject cancelPreviousPerformRequestsWithTarget:self selector:@selector(finishMorph) object:nil];
    _collapsing = NO;
    self.layer.mask = nil;
    [_surface.layer removeAnimationForKey:@"ink"];
}

- (void)resetIsland {
    if (!_island) return;
    [self stopMorph];
    [NSObject cancelPreviousPerformRequestsWithTarget:self selector:@selector(layoutCard) object:nil];
    [NSObject cancelPreviousPerformRequestsWithTarget:self selector:@selector(settle) object:nil];
    _settled = _canCompact = _compact = NO;
}

- (void)settle {
    _settled = YES;
    [self layoutCard];
}

- (NSSize)capsuleSize {
    return NSMakeSize(MIN(NSWidth(_anchor), _notchWidth ? _notchWidth + 186 : 240), _barHeight);
}

- (void)finishMorph {
    [self stopMorph];
    _compact = _settled && !_hovered && !_controls.count && !NSWorkspace.sharedWorkspace.voiceOverEnabled;
    [self layoutCard];
}

- (void)layoutCapsule {
    NSSize size = self.capsuleSize;
    CGFloat w = size.width;
    NSRect frame = NSMakeRect(round(NSMidX(_anchor) - w / 2), NSMinY(_anchor) - size.height, w, size.height);
    if (!NSEqualRects(self.window.frame, frame)) [self.window setFrame:frame display:NO];
    if (!self.layer.mask || !NSEqualSizes(self.layer.mask.bounds.size, size))
        [self morphFrom:NSZeroSize to:size duration:0];
    _open.frame = self.bounds;
    _history.hidden = YES;
    _message.hidden = _detail.hidden = _more.hidden = _expand.hidden = _close.hidden = YES;
    _meter.alphaValue = 0;
    [self layoutWings];
}

- (void)layoutWings {
    CGFloat w = NSWidth(self.bounds);
    CGFloat inset = _compact ? 16 : (_notchWidth ? 38 : 20);
    CGFloat side = (w - _notchWidth) / 2 - inset - 6;
    CGFloat y = NSHeight(self.bounds) - round((_barHeight + 18) / 2);
    _source.hidden = _compact;
    NSTextField *left = _compact ? _titleLabel : _source;
    left.frame = NSMakeRect(inset, y, side, 18);
    _percent.frame = NSMakeRect(w - inset - side, y, side, 18);
}

// Keep the title and message full-width. The footer owns all secondary text and controls.
- (void)layoutCard {
    if (!_target) return;
    BOOL collapse = _settled && !_hovered && !_controls.count && !NSWorkspace.sharedWorkspace.voiceOverEnabled;
    BOOL expand = _compact && !collapse;
    NSSize previous = self.bounds.size;
    if (collapse) {
        if (!_compact && !_reduce) {
            if (!_collapsing) {
                _collapsing = YES;
                [self morphFrom:previous to:self.capsuleSize duration:0.30];
                [self performSelector:@selector(finishMorph) withObject:nil afterDelay:0.30];
            }
            return;
        }
        _compact = YES;
        _titleLabel.maximumNumberOfLines = 1;
        _titleLabel.font = [NSFont systemFontOfSize:12 weight:NSFontWeightSemibold];
        [self layoutCapsule];
        return;
    }
    if (_island) {
        if (_collapsing) [self stopMorph];
        _compact = NO;
        _titleLabel.font = [NSFont systemFontOfSize:15 weight:NSFontWeightSemibold];
        _titleLabel.maximumNumberOfLines = 2;
        _message.hidden = NO;
    }
    CGFloat w = NSWidth(_anchor);
    CGFloat inset = _island ? (_notchWidth ? 38 : 20) : (w < 220 ? 12 : 16);
    CGFloat textWidth = w - 2 * inset;
    BOOL reveal = _page || _hovered || _controls.count || NSWorkspace.sharedWorkspace.voiceOverEnabled;
    _history.hidden = !_allowHistory || !reveal;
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
    CGFloat secondarySpace = (_history && !_history.hidden ? secondaryWidth + 4 : 0) + (_more.hidden ? 0 : secondaryWidth + 4) + (_close.hidden ? 0 : secondaryWidth + 4);
    CGFloat expandWidth = MIN(MAX(52, ceil(_expand.intrinsicContentSize.width) + 20), textWidth - secondarySpace);
    CGFloat actions = _form ? 0 : (_expand.hidden ? 0 : expandWidth + 4) + secondarySpace;
    CGFloat percentWidth = _island || _percent.hidden ? 0 : 44;
    BOOL hasInfo = !_detail.hidden || percentWidth > 0;
    BOOL split = actions && hasInfo && textWidth - actions - percentWidth < 92;
    CGFloat footerHeight = hasInfo || actions ? 30 : 0;
    if (split) footerHeight += 24;
    CGFloat cardHeight = _barHeight + 26 + primaryHeight + footerHeight + (_meter.task ? 10 : 0);
    NSUInteger columns = _page ? 1 : w >= 330 && _controls.count >= 3 ? 3 : w >= 248 ? 2 : 1;
    NSButton *submit = _form && _controls.lastObject.tag == MDNConfirm ? _controls.lastObject : nil;
    NSUInteger choices = _controls.count - (submit ? 1 : 0);
    if (_form && choices) {
        CGFloat widest = 80;
        for (NSUInteger i = 0; i < choices; i++) {
            NSButton *button = _controls[i];
            widest = MAX(widest, [button.toolTip sizeWithAttributes:@{NSFontAttributeName:button.font}].width + 44);
        }
        columns = MIN(choices, MIN(3, MAX(1, floor((textWidth + 8) / (widest + 8)))));
    }
    NSUInteger rows = (choices + columns - 1) / columns;
    CGFloat menuHeight = _form ? rows * 40 + (_comment ? 40 : 0) + 52 : (rows ? rows * 34 + 8 : 0);
    CGFloat h = cardHeight + menuHeight;
    NSRect frame = NSMakeRect(NSMinX(_anchor), NSMinY(_anchor) - (_bottom ? 0 : h), w, h);
    if (!NSEqualRects(frame, self.window.frame)) [self.window setFrame:frame display:NO];

    CGFloat base = _bottom ? 0 : menuHeight;
    CGFloat top = base + cardHeight - _barHeight;
    _open.frame = NSMakeRect(0, base, w, cardHeight);
    _titleLabel.frame = NSMakeRect(inset, top - 13 - titleHeight, textWidth, titleHeight);
    _message.frame = NSMakeRect(inset, top - 13 - primaryHeight, textWidth, bodyHeight);
    CGFloat footerY = base + 11 + (_meter.task ? 10 : 0);
    CGFloat right = w - inset;
    for (NSButton *button in (_history ? @[_expand, _close, _more, _history] : @[_expand, _close, _more])) {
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

    if (_island && _meter.task && !_meter.hidden)
        [_meter setFraction:[_meter.accessibilityValue doubleValue] remaining:0];
    if (_island) {
        [self layoutWings];
        if (!self.layer.mask || !NSEqualSizes(previous, self.bounds.size))
            [self morphFrom:previous to:self.bounds.size duration:expand && !_reduce ? 0.42 : 0];
    }

    // Grow the menu away from the anchor so its toggle stays under the pointer.
    CGFloat menuTop = _bottom ? h - 12 : menuHeight - 2;
    if (_form) {
        CGFloat cell = (textWidth + 8) / columns;
        for (NSUInteger i = 0; i < choices; i++) {
            _controls[i].frame = NSMakeRect(inset + (i % columns) * cell,
                menuHeight - 32 - (i / columns) * 40, cell - 8, 32);
        }
        _commentLabel.frame = NSMakeRect(inset, 59, 36, 18);
        _comment.frame = NSMakeRect(inset + 38, 54, textWidth - 38, 28);
        CGFloat cancelWidth = MIN(84, floor(textWidth / 3));
        _expand.frame = NSMakeRect(inset, 14, cancelWidth, 32);
        submit.frame = NSMakeRect(inset + cancelWidth + 8, 14, textWidth - cancelWidth - 8, 32);
        return;
    }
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
    _page = [data[@"page"] boolValue];
    _form = [data[@"form"] boolValue];
    _expand.keyEquivalent = _form ? @"\033" : @"";
    _expand.keyEquivalentModifierMask = 0;
    _open.hidden = _form;
    [_close setAccessibilityLabel:_page ? @"退出灵动岛详情" : @"关闭通知"];
    _allowHistory = [data[@"history"] boolValue];
    BOOL focusComment = data[@"comment"] && ![_draft isEqualToString:data[@"comment"]];
    self.draft = data[@"comment"];
    [self setButtons:data[@"buttons"]];
    if (_form) {
        for (NSButton *button in _controls) {
            BOOL submit = button.tag == MDNConfirm;
            BOOL selected = button.tag == [data[@"selected"] integerValue];
            if (submit) {
                button.enabled = ![data[@"needsChoice"] boolValue];
                button.keyEquivalent = @"\r";
                button.keyEquivalentModifierMask = NSEventModifierFlagCommand;
                button.toolTip = [button.title stringByAppendingString:@"  ⌘↩"];
            } else if (selected) {
                button.title = [@"✓  " stringByAppendingString:button.title];
                [button setAccessibilitySelected:YES];
                button.layer.borderWidth = 1;
                button.layer.borderColor = _meter.accent.CGColor;
            }
            NSColor *accent = submit && [data[@"danger"] boolValue] ? NSColor.systemRedColor : _meter.accent;
            if (button.enabled && (selected || submit)) {
                button.layer.backgroundColor = [accent colorWithAlphaComponent:submit ? 0.40 : 0.18].CGColor;
            }
        }
    }
    _more.title = _controls.count ? @"返回" : @"更多";
    [_more setAccessibilityLabel:_controls.count ? @"收起操作" : @"更多操作"];
    [_open setAccessibilityLabel:data[@"openLabel"] ?: @"展开通知"];
    _meter.task = [data[@"taskProgress"] boolValue];
    [_meter setAccessibilityElement:_meter.task];
    [_meter setFraction:-1 remaining:0];
    _percent.stringValue = data[@"percent"] ?: data[@"status"] ?: @"";
    _percent.hidden = !_percent.stringValue.length;
    _message.maximumNumberOfLines = MAX(1, [data[@"lines"] integerValue]);
    _bottom = bottom;
    CGFloat gap = bottom ? margin : [data[@"topGap"] doubleValue];
    CGFloat y = bottom ? NSMinY(screen) + gap : NSMaxY(screen) - gap;
    BOOL entering = [data[@"enter"] boolValue];
    _reduce = [data[@"reduce"] boolValue] || [data[@"hidden"] boolValue];
    if (_island) {
        NSRect full = _target.frame;
        _notchWidth = 0;
        _barHeight = MAX(24, MIN(38, NSMaxY(full) - NSMaxY(screen)));
        if (@available(macOS 12.0, *)) {
            if (_target.safeAreaInsets.top > 0) {
                _barHeight = _target.safeAreaInsets.top;
                NSRect left = _target.auxiliaryTopLeftArea, right = _target.auxiliaryTopRightArea;
                _notchWidth = NSIsEmptyRect(left) || NSIsEmptyRect(right) ? 190 :
                    NSMinX(right) - NSMaxX(left);
            }
        }
        w = MIN(MAX(w, _notchWidth + 208), NSWidth(full) - 32);
        x = NSMidX(full) - w / 2;
        y = NSMaxY(full);
        _source.stringValue = data[@"source"] ?: @"";
        _percent.textColor = _meter.task ? _meter.accent : NSColor.secondaryLabelColor;
        double delay = [data[@"compactAfter"] doubleValue];
        if (entering || [data[@"replace"] boolValue] || (_canCompact && delay <= 0) || [data[@"hidden"] boolValue]) [self resetIsland];
        if (delay > 0 && !_canCompact) {
            _canCompact = YES;
            [self performSelector:@selector(settle) withObject:nil afterDelay:delay];
        }
    }
    _anchor = NSMakeRect(round(x), round(y), w, 0);
    [self layoutCard];
    _vertical = [data[@"x"] doubleValue] == 0.5;
    _travel = _vertical ? (bottom ? -1 : 1) * (NSHeight(panel.frame) + gap) :
        ([data[@"x"] doubleValue] == 0 ? -1 : 1) * (w + margin);
    if (_reduce || ([data[@"replace"] boolValue] && !entering)) {
        [self.layer removeAllAnimations];
    } else if (entering && _island) {
        [self morphFrom:self.cameraSize to:self.bounds.size duration:0.42];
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
    if (focusComment) {
        [panel makeKeyWindow];
        [panel makeFirstResponder:_comment];
    }
    if (!_callback) [self performSelector:@selector(hide) withObject:nil afterDelay:5];
}
@end

void *mdn_panel_create(MDNCallback callback, const void *context, bool island) {
    NSPanel *panel = [(island ? [MDNIslandPanel alloc] : [NSPanel alloc]) initWithContentRect:NSMakeRect(0, 0, 343, 59)
        styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    if (island) panel.becomesKeyOnlyIfNeeded = YES;
    panel.releasedWhenClosed = NO;
    panel.opaque = NO;
    panel.backgroundColor = NSColor.clearColor;
    panel.hidesOnDeactivate = NO;
    panel.hasShadow = YES;
    panel.level = NSStatusWindowLevel + (island ? 1 : 0);
    panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
        NSWindowCollectionBehaviorFullScreenAuxiliary | NSWindowCollectionBehaviorIgnoresCycle;
    if (island) panel.collectionBehavior |= NSWindowCollectionBehaviorStationary;
    MDNToastView *view = [[MDNToastView alloc] initWithFrame:panel.contentView.bounds island:island];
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
