// All entry points and callbacks run on the main thread.
#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>

typedef void (*MDNCallback)(const void *, int, const void *, size_t);
enum { MDNOpen = 1, MDNClose, MDNExpand, MDNEnter, MDNLeave, MDNMore, MDNHistory = 10, MDNWake, MDNManage, MDNConfirm = 50 };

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

NSColor *mdn_color(id value) {
    if (![value isKindOfClass:NSString.class]) return nil;
    NSString *hex = [value hasPrefix:@"#"] ? [value substringFromIndex:1] : value;
    if (hex.length != 6 && hex.length != 8) return nil;
    unsigned rgb;
    NSScanner *scanner = [NSScanner scannerWithString:hex];
    scanner.charactersToBeSkipped = nil;
    if (![scanner scanHexInt:&rgb] || !scanner.isAtEnd) return nil;
    CGFloat alpha = hex.length == 8 ? (rgb & 255) / 255. : 1;
    if (hex.length == 8) rgb >>= 8;
    return [NSColor colorWithSRGBRed:(rgb >> 16) / 255. green:((rgb >> 8) & 255) / 255.
                               blue:(rgb & 255) / 255. alpha:alpha];
}

static NSString *mdn_age_text(double epoch) {
    if (epoch <= 0) return @"";
    NSTimeInterval now = NSDate.date.timeIntervalSince1970;
    NSTimeInterval delta = now - floor(epoch);
    if (delta < 0) delta = 0;
    if (delta < 60) return @"刚刚";
    if (delta < 3600) return [NSString stringWithFormat:@"%.0f 分钟前", floor(delta / 60.0)];
    NSDate *date = [NSDate dateWithTimeIntervalSince1970:floor(epoch)];
    NSDate *nowDate = [NSDate dateWithTimeIntervalSince1970:now];
    NSCalendar *cal = NSCalendar.currentCalendar;
    NSInteger days = [cal ordinalityOfUnit:NSCalendarUnitDay inUnit:NSCalendarUnitEra forDate:date] -
                     [cal ordinalityOfUnit:NSCalendarUnitDay inUnit:NSCalendarUnitEra forDate:nowDate];
    NSDateFormatter *fmt = [NSDateFormatter new];
    fmt.locale = [NSLocale localeWithLocaleIdentifier:@"zh_CN"];
    if (days <= 0) {
        fmt.dateFormat = @"HH:mm";
        return [fmt stringFromDate:date];
    }
    if (days == 1) {
        fmt.dateFormat = @"HH:mm";
        return [@"昨天 " stringByAppendingString:[fmt stringFromDate:date]];
    }
    NSInteger year = [cal component:NSCalendarUnitYear fromDate:date];
    NSInteger nowYear = [cal component:NSCalendarUnitYear fromDate:nowDate];
    fmt.dateFormat = year == nowYear ? @"MM-dd HH:mm" : @"yyyy-MM-dd";
    return [fmt stringFromDate:date];
}

// The title and summary share one native button and one accessibility target.
@interface MDNHistoryRow : NSButton
@property(nonatomic, strong) NSTextField *headline, *summary, *time;
@property(nonatomic, strong) NSImageView *arrow, *status;
@end

@implementation MDNHistoryRow
- (instancetype)initWithFrame:(NSRect)frame {
    self = [super initWithFrame:frame];
    if (!self) return nil;
    self.bordered = NO;
    self.title = @"";
    self.wantsLayer = YES;
    self.layer.cornerRadius = 8;
    [self addTrackingArea:[[NSTrackingArea alloc] initWithRect:NSZeroRect
        options:NSTrackingMouseEnteredAndExited | NSTrackingActiveAlways | NSTrackingInVisibleRect
        owner:self userInfo:nil]];
    _arrow = [NSImageView imageViewWithImage:[NSImage imageWithSystemSymbolName:@"chevron.right" accessibilityDescription:nil]];
    _arrow.contentTintColor = NSColor.secondaryLabelColor;
    [_arrow setAccessibilityElement:NO];
    [self addSubview:_arrow];
    _status = [NSImageView new];
    [_status setAccessibilityElement:NO];
    [self addSubview:_status];
    _time = [NSTextField labelWithString:@""];
    _time.font = [NSFont monospacedDigitSystemFontOfSize:12 weight:NSFontWeightRegular];
    _time.textColor = NSColor.secondaryLabelColor;
    _time.alignment = NSTextAlignmentRight;
    _headline = [NSTextField labelWithString:@""];
    _summary = [NSTextField labelWithString:@""];
    _headline.font = [NSFont systemFontOfSize:13 weight:NSFontWeightMedium];
    _summary.font = [NSFont systemFontOfSize:12];
    _summary.textColor = NSColor.secondaryLabelColor;
    for (NSTextField *text in @[_headline, _summary, _time]) {
        text.lineBreakMode = NSLineBreakByTruncatingTail;
        text.maximumNumberOfLines = 1;
        [text setAccessibilityElement:NO];
        [self addSubview:text];
    }
    return self;
}
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (void)layout {
    [super layout];
    CGFloat right = NSWidth(self.bounds);
    _arrow.frame = NSMakeRect(right - 16, 17, 16, 16);
    _time.frame = NSMakeRect(right - 112, 7, 90, 16);
    _status.frame = NSMakeRect(6, 16, 18, 18);
    CGFloat width = MAX(0, right - 30 - 114);
    _headline.frame = NSMakeRect(30, 6, width, 18);
    _summary.frame = NSMakeRect(30, 25, MAX(0, right - 30 - 28), 16);
}
- (void)mouseEntered:(NSEvent *)event {
    self.layer.backgroundColor = [NSColor colorWithWhite:1 alpha:0.1].CGColor;
}
- (void)mouseExited:(NSEvent *)event {
    self.layer.backgroundColor = nil;
}
- (NSView *)hitTest:(NSPoint)point {
    return [super hitTest:point] ? self : nil;
}
@end

static CGFloat mdn_linear(CGFloat value) {
    return value <= 0.04045 ? value / 12.92 : pow((value + 0.055) / 1.055, 2.4);
}

static CGFloat mdn_luminance(NSColor *color) {
    NSColor *rgb = [color colorUsingColorSpace:NSColorSpace.sRGBColorSpace];
    return 0.2126 * mdn_linear(rgb.redComponent) + 0.7152 * mdn_linear(rgb.greenComponent) +
           0.0722 * mdn_linear(rgb.blueComponent);
}

static const CGFloat kMDNBubbleTailHeight = 8;
static const CGFloat kMDNBubbleTailHalfWidth = 8;

// NSView backing layers anchor at (0, 0), so translate after scaling to keep the tip fixed.
static CATransform3D mdn_scale_at(CGFloat scale, CGFloat x, CGFloat y) {
    CATransform3D transform = CATransform3DIdentity;
    transform.m11 = transform.m22 = scale;
    transform.m41 = (1 - scale) * x;
    transform.m42 = (1 - scale) * y;
    return transform;
}

static CGPathRef mdn_bubble_path(CGFloat width, CGFloat cardHeight, CGFloat tipX, CGFloat radius,
                                 CGFloat tailHeight, CGFloat tailHalf) CF_RETURNS_RETAINED {
    CGMutablePathRef path = CGPathCreateMutable();
    CGPathMoveToPoint(path, NULL, radius, 0);
    CGPathAddLineToPoint(path, NULL, width - radius, 0);
    CGPathAddArcToPoint(path, NULL, width, 0, width, radius, radius);
    CGPathAddLineToPoint(path, NULL, width, cardHeight - radius);
    CGPathAddArcToPoint(path, NULL, width, cardHeight, width - radius, cardHeight, radius);
    CGPathAddLineToPoint(path, NULL, tipX + tailHalf, cardHeight);
    CGPathAddLineToPoint(path, NULL, tipX, cardHeight + tailHeight);
    CGPathAddLineToPoint(path, NULL, tipX - tailHalf, cardHeight);
    CGPathAddLineToPoint(path, NULL, radius, cardHeight);
    CGPathAddArcToPoint(path, NULL, 0, cardHeight, 0, cardHeight - radius, radius);
    CGPathAddLineToPoint(path, NULL, 0, radius);
    CGPathAddArcToPoint(path, NULL, 0, 0, radius, 0, radius);
    CGPathCloseSubpath(path);
    return path;
}

@interface MDNToastButton : NSButton
@end
@implementation MDNToastButton
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
@end

// Nonactivating panels dim standard button bezels even when actions are available.
@interface MDNActionButton : NSButton
@property(nonatomic) BOOL primary, danger, island, hovered, form;
@end

@implementation MDNActionButton
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (void)updateColors {
    if (_form || !self.superview) return;
    [self.effectiveAppearance performAsCurrentDrawingAppearance:^{
        BOOL dark = [[self.effectiveAppearance bestMatchFromAppearancesWithNames:
            @[NSAppearanceNameAqua, NSAppearanceNameDarkAqua]] isEqual:NSAppearanceNameDarkAqua];
        NSColor *fill = [NSColor colorWithWhite:dark ? 0.16 : 0.94 alpha:1];
        NSColor *ink = dark ? NSColor.whiteColor : NSColor.blackColor;
        if (self.primary) {
            fill = self.island ? [NSColor colorWithWhite:0.96 alpha:1] : NSColor.controlAccentColor;
            if (!self.island && mdn_luminance(fill) < 0.32)
                fill = [fill blendedColorWithFraction:0.18 ofColor:NSColor.blackColor];
        } else if (self.danger) {
            ink = dark ? [NSColor colorWithSRGBRed:1 green:0.49 blue:0.46 alpha:1] :
                         [NSColor colorWithSRGBRed:0.73 green:0.12 blue:0.14 alpha:1];
        }
        if (self.hovered) {
            CGFloat brightness = mdn_luminance(fill);
            BOOL lighten = self.primary ? (brightness >= 0.179 && brightness < 0.65) : dark;
            fill = [fill blendedColorWithFraction:self.primary ? 0.12 : 0.045
                                         ofColor:lighten ? NSColor.whiteColor : NSColor.blackColor];
        }
        if (self.primary) ink = mdn_luminance(fill) > 0.179 ? NSColor.blackColor : NSColor.whiteColor;
        self.layer.backgroundColor = fill.CGColor;
        self.attributedTitle = [[NSAttributedString alloc] initWithString:self.title attributes:@{
            NSFontAttributeName:self.font, NSForegroundColorAttributeName:ink
        }];
    }];
}
- (void)viewDidChangeEffectiveAppearance {
    [super viewDidChangeEffectiveAppearance];
    [self updateColors];
}
- (void)mouseEntered:(NSEvent *)event {
    _hovered = YES;
    [self updateColors];
}
- (void)mouseExited:(NSEvent *)event {
    _hovered = NO;
    [self updateColors];
}
@end

@interface MDNToastView : NSView
@property(nonatomic) MDNCallback callback;
@property(nonatomic) const void *context;
@property(nonatomic) BOOL hovered, allowClose, allowMore, prominent, vertical, bottom;
@property(nonatomic) NSRect anchor;
@property(nonatomic) CGFloat travel, padding;
@property(nonatomic, strong) NSDictionary *profile;
@property(nonatomic, strong) NSView *surface, *material;
@property(nonatomic, strong) CAShapeLayer *bubbleMask;
@property(nonatomic) CGFloat bubbleTrayX, bubbleTailX;
@property(nonatomic, strong) NSScrollView *longBody, *choiceScroll;
@property(nonatomic, strong) NSTextField *titleLabel, *detail, *message, *percent;
@property(nonatomic, strong) NSButton *open, *close, *expand, *more, *history;
@property(nonatomic) BOOL page, allowHistory, form, front, latest;
@property(nonatomic, strong) NSTextField *comment, *commentLabel;
@property(nonatomic, copy) NSString *draft;
@property(nonatomic, strong) MDNBar *meter;
@property(nonatomic, strong) NSMutableArray<NSButton *> *controls, *recent;
@property(nonatomic, strong) NSButton *manage;
@property(nonatomic, strong) id globalMouse, localMouse;
@property(nonatomic) BOOL overTrigger, watchFollow;
@property(nonatomic) NSSize triggerSize;
@property(nonatomic) NSTimeInterval triggerDelay;
@property(nonatomic, strong) NSTimer *wakeTimer;
@property(nonatomic, strong) NSScreen *target;
@property(nonatomic) BOOL follow;
@property(nonatomic) BOOL island, windowMode, reduce, canCompact, settled, compact, collapsing;
@property(nonatomic) CGFloat notchWidth, barHeight, islandRadius;
@property(nonatomic, strong) NSTextField *source;
@property(nonatomic) double arrival;
@property(nonatomic) BOOL showsAge;
@property(nonatomic, strong) NSTimer *ageTimer;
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
    MDNToastButton *button = [[MDNToastButton alloc] initWithFrame:NSZeroRect];
    button.title = @"";
    button.target = self;
    button.action = @selector(pressed:);
    button.bordered = NO;
    button.tag = tag;
    button.font = [NSFont systemFontOfSize:12 weight:NSFontWeightMedium];
    button.contentTintColor = NSColor.labelColor;
    [_surface addSubview:button];
    return button;
}

- (instancetype)initWithFrame:(NSRect)frame mode:(NSInteger)mode {
    self = [super initWithFrame:frame];
    if (!self) return nil;
    BOOL island = mode == 1;
    _windowMode = mode == 2;
    _island = island;
    _islandRadius = 32;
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
    _material = material;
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
    _meter.accent = NSColor.controlAccentColor;
    if (island) {
        _meter.accent = [NSColor colorWithSRGBRed:0.33 green:0.90 blue:0.78 alpha:1];
        _source = [self label:[NSFont systemFontOfSize:12 weight:NSFontWeightMedium] color:NSColor.secondaryLabelColor];
        _percent.alphaValue = 1;
        _recent = [NSMutableArray array];
        _manage = [self button:MDNManage];
        _manage.title = @"更多";
        _manage.hidden = YES;
        [_manage setAccessibilityLabel:@"打开历史记录管理面板"];
    }

    _meter.hidden = YES;
    [_meter setAccessibilityRole:NSAccessibilityProgressIndicatorRole];
    [_meter setAccessibilityLabel:@"任务进度"];
    [_meter setAccessibilityMinValue:@0];
    [_meter setAccessibilityMaxValue:@1];
    [_surface addSubview:_meter];
    _open = [self button:MDNOpen];
    _history = [self button:MDNHistory];
    _history.hidden = YES;
    _expand = [self button:MDNExpand];
    _expand.wantsLayer = YES;
    _expand.layer.cornerRadius = 12;
    _expand.layer.backgroundColor = [NSColor colorWithWhite:0.55 alpha:0.18].CGColor;
    _expand.font = [NSFont systemFontOfSize:12 weight:NSFontWeightMedium];
    _more = [self button:MDNMore];
    [_more setAccessibilityLabel:@"更多操作"];
    _controls = [NSMutableArray array];
    _close = [self button:MDNClose];
    [_close setAccessibilityLabel:@"关闭通知"];
    _history.image = [NSImage imageWithSystemSymbolName:@"clock.arrow.circlepath" accessibilityDescription:nil];
    _close.image = [NSImage imageWithSystemSymbolName:@"xmark" accessibilityDescription:nil];
    _history.imagePosition = NSImageOnly;
    _close.imagePosition = NSImageOnly;
    _history.toolTip = @"查看全部历史";
    [_history setAccessibilityLabel:_history.toolTip];
    if (island) {
        for (NSButton *tool in @[_history, _close, _more]) {
            tool.wantsLayer = YES;
            tool.layer.cornerRadius = 12;
            tool.layer.backgroundColor = [NSColor colorWithWhite:1 alpha:0.14].CGColor;
            tool.imagePosition = NSImageOnly;
        }
        _titleLabel.textColor = NSColor.whiteColor;
        _detail.alphaValue = 0.78;
    }
    [self addTrackingArea:[[NSTrackingArea alloc]
        initWithRect:NSZeroRect
        options:NSTrackingMouseEnteredAndExited | NSTrackingActiveAlways | NSTrackingInVisibleRect
        owner:self userInfo:nil]];
    return self;
}

- (void)pressed:(NSButton *)sender {
    if (_callback) {
        NSData *text = [(_comment.currentEditor.string ?: _comment.stringValue) dataUsingEncoding:NSUTF8StringEncoding];
        _callback(_context, (int)sender.tag, text.bytes, text.length);
    }
    else [self hide];
}

- (void)wake:(NSTimer *)timer {
    if (timer != _wakeTimer) return;
    _wakeTimer = nil;
    if (_overTrigger && _callback && (!self.window.visible || self.window.ignoresMouseEvents))
        _callback(_context, MDNWake, NULL, 0);
}

- (void)checkTrigger:(NSPoint)point {
    if (!_callback) return;
    BOOL visible = self.window.visible && !self.window.ignoresMouseEvents;
    if (visible && !_overTrigger && !_latest) return;
    BOOL inside = NO;
    for (NSScreen *screen in NSScreen.screens) {
        NSRect frame = screen.frame;
        inside = NSPointInRect(point, NSMakeRect(NSMidX(frame) - _triggerSize.width / 2,
            NSMaxY(frame) - _triggerSize.height, _triggerSize.width, _triggerSize.height));
        if (inside || !_watchFollow) break;
    }
    if (inside == _overTrigger) return;
    _overTrigger = inside;
    if (!inside) {
        [_wakeTimer invalidate];
        _wakeTimer = nil;
        // A wide trigger can open the panel before the pointer enters its bounds.
        if (visible && _page && !NSPointInRect(point, self.window.frame)) [self scheduleLeave];
    } else if (visible) {
        // Keep the trigger latched across a click until the pointer leaves it.
        return;
    } else if (_triggerDelay > 0) {
        _wakeTimer = [NSTimer scheduledTimerWithTimeInterval:_triggerDelay target:self
            selector:@selector(wake:) userInfo:nil repeats:NO];
    } else [self wake:nil];
}

- (void)beginHover {
    if (_hovered || !self.window.visible || self.window.ignoresMouseEvents) return;
    _hovered = YES;
    if (_callback) _callback(_context, MDNEnter, NULL, 0);
    [self layoutCard];
}

- (void)mouseEntered:(NSEvent *)event {
    [NSObject cancelPreviousPerformRequestsWithTarget:self selector:@selector(endHover) object:nil];
    if (_hovered) return;
    if (_island && !_page && _triggerDelay > 0)
        [self performSelector:@selector(beginHover) withObject:nil afterDelay:_triggerDelay];
    else [self beginHover];
}

- (void)mouseExited:(NSEvent *)event {
    [self scheduleLeave];
}

- (void)scheduleLeave {
    _overTrigger = NO;
    [NSObject cancelPreviousPerformRequestsWithTarget:self selector:@selector(beginHover) object:nil];
    if (!_hovered) return;
    if (_island) [self performSelector:@selector(endHover) withObject:nil afterDelay:0.18];
    else [self endHover];
}

- (void)endHover {
    BOOL editing = [self.window.firstResponder isKindOfClass:NSTextView.class];
    if (!_hovered) return;
    if (_callback && !(_island && editing)) {
        NSData *text = [(_comment.currentEditor.string ?: _comment.stringValue) dataUsingEncoding:NSUTF8StringEncoding];
        _callback(_context, MDNLeave, text.bytes, text.length);
    }
    _hovered = NO;
    [self layoutCard];
}

- (void)hide {
    [NSObject cancelPreviousPerformRequestsWithTarget:self];
    [self.layer removeAllAnimations];
    [self resetIsland];
    [self.window orderOut:nil];
    _hovered = NO;
    _target = nil;
    [_longBody removeFromSuperview];
    _longBody = nil;
    _source.stringValue = @"";
    _titleLabel.stringValue = _message.stringValue = _detail.stringValue = _percent.stringValue = @"";
    [_meter setFraction:-1 remaining:0];
    [self setButtons:@[]];
    [self updateHistoryRows:@[]];
    _manage.hidden = YES;
    [_choiceScroll removeFromSuperview];
    _choiceScroll = nil;
    self.draft = nil;
    [_open setAccessibilityLabel:@""];
    [_ageTimer invalidate];
    _ageTimer = nil;
    _showsAge = NO;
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
    [_longBody removeFromSuperview];
    _longBody = nil;
    CALayer *current = self.layer.presentationLayer ?: self.layer;
    CAAnimationGroup *exit = [CAAnimationGroup animation];
    CGFloat duration = _island ? 0.25 : _windowMode ? 0.16 : 0.167;
    if (_windowMode) {
        CABasicAnimation *shrink = [CABasicAnimation animationWithKeyPath:@"transform"];
        shrink.fromValue = [NSValue valueWithCATransform3D:current.transform];
        shrink.toValue = [NSValue valueWithCATransform3D:mdn_scale_at(0.9, _bubbleTailX, NSHeight(self.bounds))];
        CABasicAnimation *fade = [CABasicAnimation animationWithKeyPath:@"opacity"];
        fade.fromValue = @(current.opacity);
        fade.toValue = @0;
        exit.animations = @[shrink, fade];
    } else {
        CABasicAnimation *slide = [CABasicAnimation animationWithKeyPath:self.slidePath];
        slide.fromValue = [current valueForKeyPath:self.slidePath];
        slide.toValue = _island ? @0 : @(_travel);
        CABasicAnimation *fade = [CABasicAnimation animationWithKeyPath:@"opacity"];
        fade.fromValue = @(current.opacity);
        fade.toValue = @0;
        exit.animations = @[slide, fade];
    }
    exit.duration = duration;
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
        _comment = [NSTextField textFieldWithString:draft];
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

- (void)updateHistoryRows:(NSArray<NSDictionary *> *)rows {
    for (NSUInteger i = 0; i < rows.count; i++) {
        NSDictionary *item = rows[i];
        if (i == _recent.count) {
            MDNHistoryRow *row = [[MDNHistoryRow alloc] initWithFrame:NSZeroRect];
            row.target = self;
            row.action = @selector(pressed:);
            [_surface addSubview:row];
            [_recent addObject:row];
        }
        MDNHistoryRow *row = (MDNHistoryRow *)_recent[i];
        row.tag = 1000 + i;
        NSArray *status = @{
            @"running": @[@"clock", NSColor.systemBlueColor],
            @"succeeded": @[@"checkmark.circle", _meter.accent],
            @"failed": @[@"exclamationmark.circle", NSColor.systemRedColor],
            @"cancelled": @[@"xmark.circle", NSColor.secondaryLabelColor],
            @"interrupted": @[@"pause.circle", NSColor.systemOrangeColor]
        }[item[@"state"] ?: @""] ?: @[@"bell", NSColor.secondaryLabelColor];
        row.status.image = [NSImage imageWithSystemSymbolName:status[0] accessibilityDescription:nil];
        row.status.contentTintColor = status[1];
        NSString *body = [item[@"body"] ?: @"" stringByReplacingOccurrencesOfString:@"\n" withString:@" "];
        NSString *label = item[@"status"];
        NSString *source = [item[@"source"] length] ? item[@"source"] : item[@"group"];
        if ([source isEqualToString:@"通知"]) source = @"";
        NSMutableArray *parts = [NSMutableArray array];
        if (source.length) [parts addObject:source];
        if (label.length) [parts addObject:label];
        if (body.length) [parts addObject:body];
        NSString *summary = [parts componentsJoinedByString:@" · "];
        row.headline.stringValue = item[@"title"];
        double timestamp = [item[@"timestamp"] doubleValue];
        row.time.stringValue = timestamp > 0 ? mdn_age_text(timestamp) : (item[@"time"] ?: @"");
        row.summary.stringValue = summary;
        row.summary.hidden = NO;
        row.needsLayout = YES;
        [row setAccessibilityLabel:[NSString stringWithFormat:@"查看历史通知，%@，%@，%@，%@，%@",
            source.length ? source : @"通知", label.length ? label : @"通知", row.headline.stringValue,
            row.time.stringValue, body]];
    }
    while (_recent.count > rows.count) {
        [_recent.lastObject removeFromSuperview];
        [_recent removeLastObject];
    }
}

- (void)setButtons:(NSArray<NSArray *> *)buttons {
    NSMutableArray<NSButton *> *list = _controls;
    BOOL hasPrimary = NO;
    while (list.count > buttons.count) {
        [list.lastObject removeFromSuperview];
        [list removeLastObject];
    }
    for (NSUInteger i = 0; i < buttons.count; i++) {
        if (list.count == i) {
            MDNActionButton *button = [MDNActionButton buttonWithTitle:@"" target:self action:@selector(pressed:)];
            button.bordered = NO;
            button.wantsLayer = YES;
            button.lineBreakMode = NSLineBreakByTruncatingTail;
            [button addTrackingArea:[[NSTrackingArea alloc] initWithRect:NSZeroRect
                options:NSTrackingMouseEnteredAndExited | NSTrackingActiveAlways | NSTrackingInVisibleRect
                owner:button userInfo:nil]];
            [_surface addSubview:button];
            [list addObject:button];
        }
        MDNActionButton *button = (MDNActionButton *)list[i];
        button.tag = [buttons[i][0] integerValue];
        button.layer.borderWidth = 0;
        button.layer.cornerRadius = _form ? 8 : 16;
        button.enabled = YES;
        button.keyEquivalent = @"";
        [button setAccessibilitySelected:NO];
        button.title = buttons[i][1];
        button.toolTip = button.title;
        [button setAccessibilityLabel:_form ? nil : button.title];
        NSString *style = [buttons[i] count] > 2 ? buttons[i][2] : nil;
        button.island = _island;
        button.form = _form;
        button.primary = !hasPrimary && [style isEqual:@"primary"];
        hasPrimary |= button.primary;
        button.danger = [style isEqual:@"danger"];
        button.font = [NSFont systemFontOfSize:13 weight:button.primary ? NSFontWeightSemibold : NSFontWeightMedium];
        if (_form) button.layer.backgroundColor = [NSColor colorWithWhite:0.55 alpha:0.15].CGColor;
        else [button updateColors];
    }
}

// Both states use the same four curves so Core Animation can interpolate the camera shoulders.
- (CGPathRef)islandPath:(NSSize)size CF_RETURNS_RETAINED {
    CGFloat top = NSHeight(self.bounds), bottom = top - size.height;
    CGFloat shoulder = _notchWidth ? MIN(MIN(18, _islandRadius), size.height * 0.18) : 0;
    CGFloat left = (NSWidth(self.bounds) - size.width) / 2 + shoulder;
    CGFloat right = NSWidth(self.bounds) - left;
    CGFloat r = MIN(_islandRadius, size.height / 2);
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

- (void)setIslandRadius:(CGFloat)radius {
    if (!_island || _islandRadius == radius) return;
    _islandRadius = radius;
    if (_target && !_collapsing)
        [self morphFrom:NSZeroSize to:self.bounds.size duration:0];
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

- (void)layoutBubbleMaskWithWidth:(CGFloat)w cardHeight:(CGFloat)h {
    CGFloat radius = _profile[@"radius"] ? [_profile[@"radius"] doubleValue] : 18;
    CGFloat r = MIN(radius, MIN(w, h) / 2);
    CGFloat half = kMDNBubbleTailHalfWidth;
    CGFloat minX = r + half, maxX = w - r - half;
    CGFloat tip = _bubbleTrayX > 0 ? _bubbleTrayX - NSMinX(_anchor) : w / 2;
    tip = minX > maxX ? w / 2 : MIN(MAX(tip, minX), maxX);
    _bubbleTailX = tip;
    if (!_bubbleMask) {
        _bubbleMask = [CAShapeLayer layer];
        _bubbleMask.contentsScale = self.window.backingScaleFactor ?: NSScreen.mainScreen.backingScaleFactor ?: 2;
        self.layer.mask = _bubbleMask;
    }
    _bubbleMask.frame = CGRectMake(0, 0, w, h + kMDNBubbleTailHeight);
    CGPathRef path = mdn_bubble_path(w, h, tip, r, kMDNBubbleTailHeight, half);
    _bubbleMask.path = path;
    CGPathRelease(path);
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
    } else if (_windowMode) {
        _titleLabel.font = [NSFont systemFontOfSize:15 weight:NSFontWeightSemibold];
        _titleLabel.maximumNumberOfLines = 2;
        _message.hidden = NO;
    }
    CGFloat w = NSWidth(_anchor);
    CGFloat inset = _island ? (_notchWidth ? 38 : 20) : MIN(_padding ?: (w < 220 ? 12 : 16), MAX(12, (w - 136) / 2));
    CGFloat textWidth = w - 2 * inset;
    BOOL reveal = _windowMode || _page || _hovered || _controls.count || NSWorkspace.sharedWorkspace.voiceOverEnabled;
    BOOL showTools = _windowMode || _latest || (!_form && _controls.count) || _hovered || NSWorkspace.sharedWorkspace.voiceOverEnabled;
    _history.hidden = !_allowHistory || !showTools;
    BOOL headerTools = _island || _windowMode || _allowHistory;
    _close.hidden = !_allowClose || !(headerTools ? showTools : reveal);
    CGFloat toolStep = _island ? 34 : 42;
    CGFloat toolsWidth = headerTools ? ((_history.hidden ? 0 : toolStep) + (_close.hidden ? 0 : toolStep)) : 0;
    _more.hidden = !_allowMore || !reveal;
    _expand.hidden = !_callback || (!_prominent && (!reveal || !_expand.title.length));
    _meter.alphaValue = _meter.task || reveal ? 1 : 0;
    _detail.hidden = !_detail.stringValue.length;

    NSInteger lines = _message.maximumNumberOfLines;
    if (_page) _message.maximumNumberOfLines = 0;
    CGFloat natural = _message.stringValue.length ?
        ceil([_message.cell cellSizeForBounds:NSMakeRect(0, 0, textWidth, CGFLOAT_MAX)].height) : 0;
    _message.maximumNumberOfLines = lines;
    CGFloat bodyHeight = MIN(natural, lines * MAX(18., ceil(_message.font.pointSize * 1.5)));
    CGFloat titleWidth = MAX(1, textWidth - toolsWidth);
    CGFloat titleHeight = MAX(20, MIN(MAX(40., _titleLabel.font.pointSize * 3), ceil([_titleLabel.cell
        cellSizeForBounds:NSMakeRect(0, 0, titleWidth, 10000)].height)));
    if (!_island) {
        // Reserve room for the action menu and footer even with 20 large text lines.
        CGFloat available = (_bottom ? NSMaxY(_target.visibleFrame) - NSMinY(_anchor) :
            NSMinY(_anchor) - NSMinY(_target.visibleFrame));
        bodyHeight = MIN(bodyHeight, MAX(0, available - titleHeight - 184));
    }
    CGFloat primaryHeight = titleHeight + (bodyHeight ? 4 + bodyHeight : 0);
    CGFloat secondaryWidth = _island ? 30 : w < 220 ? 32 : 38;
    CGFloat secondarySpace = (_more.hidden ? 0 : secondaryWidth + 4) +
        (headerTools || _close.hidden ? 0 : secondaryWidth + 4);
    CGFloat expandWidth = MAX(0, MIN(MAX(52, ceil(_expand.intrinsicContentSize.width) + 20), textWidth - secondarySpace));
    CGFloat actions = _form ? 0 : (_expand.hidden ? 0 : expandWidth + 4) + secondarySpace;
    CGFloat percentWidth = _island || _percent.hidden ? 0 : (_showsAge ? 68 : 44);
    BOOL hasInfo = !_detail.hidden || percentWidth > 0;
    BOOL split = actions && hasInfo && textWidth - actions - percentWidth < 92;
    CGFloat footerHeight = hasInfo || actions ? 30 : 0;
    if (split) footerHeight += 24;
    CGFloat cardHeight = _barHeight + 26 + primaryHeight + footerHeight + (_meter.task ? 10 : 0);
    NSUInteger columns = 1;
    CGFloat widestAction = 96;
    if (!_form && _controls.count) {
        for (NSButton *action in _controls)
            widestAction = MAX(widestAction, action.intrinsicContentSize.width + 36);
        columns = textWidth >= 2 * widestAction + 8 ? 2 : 1;
    }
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
    CGFloat bottomSpace = submit || !_expand.hidden ? 52 : 12;
    CGFloat fixedHeight = (_comment ? 40 : 0) + bottomSpace;
    CGFloat footer = _manage && !_manage.hidden ? 40 : 0;
    CGFloat tail = footer + (_recent.count ? _recent.count * 50 + 12 : 0);
    CGFloat available = NSHeight(_target.visibleFrame) - cardHeight - fixedHeight - tail - 54;
    CGFloat gridHeight = MIN(rows * 40, MAX(40, MIN(320, floor(available / 40) * 40)));
    CGFloat actionHeight = 32, spacing = 8;
    CGFloat rowStep = actionHeight + spacing;
    CGFloat menuHeight = _form ? gridHeight + fixedHeight : (rows ? rows * rowStep + 8 : 0);
    menuHeight += tail;
    CGFloat h = cardHeight + menuHeight;
    CGFloat bubbleExtra = _windowMode ? kMDNBubbleTailHeight : 0;
    NSRect frame = NSMakeRect(NSMinX(_anchor), NSMinY(_anchor) - (_bottom ? 0 : h + bubbleExtra), w, h + bubbleExtra);
    if (!NSEqualRects(frame, self.window.frame)) [self.window setFrame:frame display:NO];
    if (_windowMode) [self layoutBubbleMaskWithWidth:w cardHeight:h];

    CGFloat base = _bottom ? 0 : menuHeight;
    CGFloat top = base + cardHeight - _barHeight;
    _open.frame = NSMakeRect(0, base, w, cardHeight);
    _titleLabel.frame = NSMakeRect(inset, top - 13 - titleHeight, titleWidth, titleHeight);
    _message.frame = NSMakeRect(inset, top - 13 - primaryHeight, textWidth, bodyHeight);
    if (_page && natural > bodyHeight) {
        if (!_longBody) {
            _longBody = [[NSScrollView alloc] init];
            _longBody.drawsBackground = NO;
            _longBody.hasVerticalScroller = YES;
            _longBody.scrollerStyle = NSScrollerStyleOverlay;
            NSTextField *text = [NSTextField wrappingLabelWithString:@""];
            _longBody.documentView = text;
            [_surface addSubview:_longBody];
        }
        _longBody.frame = _message.frame;
        NSTextField *text = (NSTextField *)_longBody.documentView;
        text.font = _message.font;
        text.textColor = _message.textColor;
        BOOL changed = ![text.stringValue isEqualToString:_message.stringValue];
        text.stringValue = _message.stringValue;
        text.frame = NSMakeRect(0, 0, textWidth, natural);
        if (changed) [text scrollRectToVisible:NSMakeRect(0, 0, 1, 1)];
        _message.hidden = YES;
    } else {
        [_longBody removeFromSuperview];
        _longBody = nil;
        _message.hidden = NO;
    }
    CGFloat footerY = base + 11 + (_meter.task ? 10 : 0);
    CGFloat right = w - inset;
    CGFloat toolsRight = right;
    for (NSButton *button in @[_expand, _close, _more, _history]) {
        if (button.hidden) continue;
        if (headerTools && (button == _history || button == _close)) {
            CGFloat width = _island ? 26 : 42;
            button.frame = NSMakeRect(toolsRight - width, top - 35, width, 24);
            toolsRight -= toolStep;
            continue;
        }
        CGFloat width = button == _expand ? expandWidth : secondaryWidth;
        right -= width;
        button.frame = NSMakeRect(right, footerY, width, 24);
        right -= 4;
    }
    CGFloat infoY = footerY + 3 + (split ? 24 : 0);
    if (split) right = w - inset;
    _detail.frame = NSMakeRect(inset, infoY, MAX(0, right - inset - percentWidth), 18);
    CGFloat ageWidth = MAX(40, percentWidth);
    _percent.frame = NSMakeRect(right - ageWidth, infoY, ageWidth, 18);
    _meter.frame = _meter.task ? NSMakeRect(inset, base + 13, textWidth, 4) :
        NSMakeRect(inset, base + 5, textWidth, 2);

    if (_island && _meter.task && !_meter.hidden)
        [_meter setFraction:[_meter.accessibilityValue doubleValue] remaining:0];
    if (_island) {
        [self layoutWings];
        if (!self.layer.mask || !NSEqualSizes(previous, self.bounds.size))
            [self morphFrom:previous to:self.bounds.size duration:expand && !_reduce ? 0.42 : 0];
    }

    _manage.frame = NSMakeRect(w - inset - 56, 8, 56, 28);
    CGFloat recentTop = tail;
    for (NSButton *row in _recent) {
        row.frame = NSMakeRect(inset, recentTop - 50, textWidth, 50);
        recentTop -= 50;
    }

    // Grow the menu away from the anchor so its toggle stays under the pointer.
    CGFloat menuTop = _bottom ? h - 12 : menuHeight - 2;
    BOOL scroll = _form && gridHeight < rows * 40;
    if (!scroll && _choiceScroll) {
        for (NSButton *button in _controls) {
            if (button.superview != _surface) [_surface addSubview:button];
        }
        [_choiceScroll removeFromSuperview];
        _choiceScroll = nil;
    }
    if (_form) {
        CGFloat origin = _bottom ? cardHeight : tail;
        if (scroll) {
            BOOL first = !_choiceScroll;
            if (first) {
                _choiceScroll = [[NSScrollView alloc] init];
                _choiceScroll.drawsBackground = NO;
                _choiceScroll.hasVerticalScroller = YES;
                _choiceScroll.scrollerStyle = NSScrollerStyleOverlay;
                _choiceScroll.documentView = [[NSView alloc] init];
                [_surface addSubview:_choiceScroll];
            }
            _choiceScroll.frame = NSMakeRect(inset, origin + fixedHeight, textWidth, gridHeight);
            NSView *grid = _choiceScroll.documentView;
            grid.frame = NSMakeRect(0, 0, textWidth, rows * 40);
            if (first) [grid scrollPoint:NSMakePoint(0, rows * 40 - gridHeight)];
            if (submit && submit.superview != _surface) [_surface addSubview:submit];
        }
        CGFloat cell = (textWidth + 8) / columns;
        for (NSUInteger i = 0; i < choices; i++) {
            if (scroll && _controls[i].superview != _choiceScroll.documentView)
                [_choiceScroll.documentView addSubview:_controls[i]];
            CGFloat gridTop = scroll ? rows * 40 : origin + menuHeight - tail;
            _controls[i].frame = NSMakeRect((scroll ? 0 : inset) + (i % columns) * cell,
                gridTop - 32 - (i / columns) * 40, cell - 8, 32);
        }
        _commentLabel.frame = NSMakeRect(inset, origin + bottomSpace + 7, 36, 18);
        _comment.frame = NSMakeRect(inset + 38, origin + bottomSpace + 2, textWidth - 38, 28);
        CGFloat cancelWidth = _expand.hidden ? 0 : MIN(84, floor(textWidth / 3));
        _expand.frame = NSMakeRect(inset, origin + 14, cancelWidth, 32);
        CGFloat offset = cancelWidth ? cancelWidth + 8 : 0;
        submit.frame = NSMakeRect(inset + offset, origin + 14, textWidth - offset, 32);
        return;
    }
    for (NSUInteger i = 0; i < _controls.count; i++) {
        NSUInteger row = i / columns;
        NSUInteger cells = MIN(columns, _controls.count - row * columns);
        CGFloat step = (textWidth + spacing) / cells;
        if (_controls.count == 1) step = MIN(step, widestAction + spacing);
        CGFloat start = w - inset - cells * step + spacing;
        CGFloat y = menuTop - actionHeight - row * rowStep;
        _controls[i].frame = NSMakeRect(start + (i % columns) * step, y, step - spacing, actionHeight);
    }
}

- (void)applyPalette {
    if (_island || !_surface) return;
    BOOL dark = [[self.effectiveAppearance bestMatchFromAppearancesWithNames:
        @[NSAppearanceNameAqua, NSAppearanceNameDarkAqua]] isEqual:NSAppearanceNameDarkAqua];
    NSArray *colors = _profile[dark ? @"dark" : @"light"];
    if (colors.count != 4) colors = nil;
    _surface.wantsLayer = YES;
    _surface.layer.backgroundColor = mdn_color(colors[0]).CGColor;
    _titleLabel.textColor = mdn_color(colors[1]) ?: NSColor.labelColor;
    _detail.textColor = _message.textColor = _percent.textColor = mdn_color(colors[2]) ?: NSColor.labelColor;
    _meter.accent = mdn_color(colors[3]) ?: NSColor.controlAccentColor;
    if (_meter.task) _meter.fill.backgroundColor = _meter.accent.CGColor;
}
- (void)viewDidChangeEffectiveAppearance {
    [super viewDidChangeEffectiveAppearance];
    [self applyPalette];
}
- (NSString *)ageText {
    return mdn_age_text(_arrival);
}
- (void)refreshAge:(NSTimer *)timer {
    if (!_showsAge || !_target || !self.window.visible)
        return;
    if (_meter.task && !_meter.hidden)
        return;
    _percent.stringValue = [self ageText];
    [self layoutCard];
}
- (void)syncAgeTimer {
    if (_showsAge) {
        if (!_ageTimer)
            _ageTimer = [NSTimer scheduledTimerWithTimeInterval:30
                                                         target:self
                                                       selector:@selector(refreshAge:)
                                                       userInfo:nil
                                                        repeats:YES];
    } else {
        [_ageTimer invalidate];
        _ageTimer = nil;
    }
}
- (void)show:(NSDictionary *)data {
    NSWindow *panel = self.window;
    [_wakeTimer invalidate];
    _wakeTimer = nil;
    if (panel.ignoresMouseEvents) {
        [NSObject cancelPreviousPerformRequestsWithTarget:self];
        [self.layer removeAnimationForKey:@"dismiss"];
        if (_island) [self stopMorph];
        panel.ignoresMouseEvents = NO;
    }
    BOOL follow = [data[@"follow"] boolValue];
    BOOL tray = _windowMode && [data[@"trayX"] doubleValue] > 0 &&
                [data[@"trayTop"] doubleValue] > 0;
    if (tray) {
        NSPoint point = NSMakePoint([data[@"trayX"] doubleValue], [data[@"trayTop"] doubleValue]);
        _target = NSScreen.screens.firstObject;
        for (NSScreen *screen in NSScreen.screens) {
            if (NSPointInRect(point, screen.frame)) {
                _target = screen;
                break;
            }
        }
        _follow = NO;
    } else if (!_target || follow != _follow || ![NSScreen.screens containsObject:_target]) {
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
    if (!_island) {
        _profile = data[@"profile"];
        [self applyPalette];
        CGFloat size = [_profile[@"fontSize"] doubleValue] ?: 13;
        _message.font = [NSFont systemFontOfSize:size];
        _titleLabel.font = [NSFont systemFontOfSize:size + 1 weight:NSFontWeightSemibold];
        _padding = [_profile[@"padding"] doubleValue];
        CGFloat radius = _profile[@"radius"] ? [_profile[@"radius"] doubleValue] : 18;
        panel.alphaValue = ([_profile[@"opacity"] doubleValue] ?: 100) / 100.;
#if __MAC_OS_X_VERSION_MAX_ALLOWED >= 260000
        if (@available(macOS 26.0, *)) {
            ((NSGlassEffectView *)_material).cornerRadius = radius;
            _surface.layer.masksToBounds = YES;
        }
#endif
        _surface.layer.cornerRadius = radius;
    }
    CGFloat x = NSMinX(screen) + margin + [data[@"x"] doubleValue] * (NSWidth(screen) - w - 2 * margin);
    BOOL bottom = _windowMode ? NO : [data[@"bottom"] boolValue];
    _titleLabel.stringValue = data[@"title"];
    _message.stringValue = data[@"body"];
    _detail.stringValue = data[@"detail"];
    _expand.title = data[@"expand"];
    _prominent = [data[@"prominent"] boolValue];
    _allowClose = [data[@"close"] boolValue];
    _allowMore = [data[@"more"] boolValue];
    _page = [data[@"page"] boolValue];
    if (_overTrigger && _page) _hovered = YES;
    _front = [data[@"front"] boolValue];
    _latest = [data[@"latest"] boolValue];
    _form = [data[@"form"] boolValue];
    _expand.keyEquivalent = _form ? @"\033" : @"";
    _expand.keyEquivalentModifierMask = 0;
    _open.hidden = _latest || (_form && !_front);
    [_close setAccessibilityLabel:_latest ? @"收起历史" : _page && !_front ? @"退出灵动岛详情" : @"关闭通知"];
    _allowHistory = [data[@"history"] boolValue];
    BOOL focusComment = !_front && data[@"comment"] && ![_draft isEqualToString:data[@"comment"]];
    BOOL retain = [_draft isEqualToString:data[@"retainDraft"]];
    if (retain) _form = YES;
    else self.draft = data[@"comment"];
    [self setButtons:data[@"buttons"]];
    [self updateHistoryRows:_latest ? data[@"recent"] : nil];
    _manage.hidden = ![data[@"manage"] boolValue];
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
    BOOL menu = [data[@"menu"] boolValue];
    [_more setAccessibilityLabel:menu ? @"返回通知操作" : @"更多操作"];
    if (_island)
        _more.image = [NSImage imageWithSystemSymbolName:menu ? @"chevron.left" : @"ellipsis" accessibilityDescription:nil];
    else
        _more.title = menu ? @"返回" : @"更多";
    _more.toolTip = _more.accessibilityLabel;
    _close.toolTip = _close.accessibilityLabel;
    [_open setAccessibilityLabel:data[@"openLabel"] ?: @"展开通知"];
    _meter.task = [data[@"taskProgress"] boolValue];
    [_meter setAccessibilityElement:_meter.task];
    [_meter setFraction:-1 remaining:0];
    NSString *percent = data[@"percent"] ?: @"";
    _arrival = [data[@"timestamp"] doubleValue];
    _showsAge = !percent.length && _arrival > 0 && ![data[@"latest"] boolValue];
    if (!_showsAge && !percent.length)
        percent = data[@"status"] ?: @"";
    _percent.stringValue = _showsAge ? [self ageText] : percent;
    _percent.hidden = !_percent.stringValue.length;
    _message.maximumNumberOfLines = MAX(1, [data[@"lines"] integerValue]);
    _bottom = bottom;
    CGFloat gap = bottom ? margin : [data[@"topGap"] doubleValue];
    CGFloat y = bottom ? NSMinY(screen) + gap : NSMaxY(screen) - gap;
    if (_windowMode) {
        gap = 6;
        _bubbleTrayX = [data[@"trayX"] doubleValue];
        x = _bubbleTrayX - w / 2;
        x = MAX(NSMinX(screen) + margin, MIN(x, NSMaxX(screen) - margin - w));
        y = (tray ? [data[@"trayTop"] doubleValue] : NSMaxY(screen)) - gap;
    }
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
        NSString *detailText = data[@"detail"] ?: @"";
        if (_source.stringValue.length) {
            NSString *prefix = [_source.stringValue stringByAppendingString:@" · "];
            if ([detailText hasPrefix:prefix])
                detailText = [detailText substringFromIndex:prefix.length];
            else if ([detailText isEqualToString:_source.stringValue])
                detailText = @"";
        }
        _detail.stringValue = detailText;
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
    _vertical = _windowMode || [data[@"x"] doubleValue] == 0.5;
    _travel = _vertical ? (bottom ? -1 : 1) * (NSHeight(panel.frame) + gap) :
        ([data[@"x"] doubleValue] == 0 ? -1 : 1) * (w + margin);
    if (_reduce || ([data[@"replace"] boolValue] && !entering)) {
        [self.layer removeAllAnimations];
    } else if (entering && _island) {
        [self morphFrom:self.cameraSize to:self.bounds.size duration:0.42];
    } else if (entering && _windowMode) {
        CGPoint tip = CGPointMake(_bubbleTailX, NSHeight(self.bounds));
        CAKeyframeAnimation *pop = [CAKeyframeAnimation animationWithKeyPath:@"transform"];
        pop.values = @[
            [NSValue valueWithCATransform3D:mdn_scale_at(0.86, tip.x, tip.y)],
            [NSValue valueWithCATransform3D:mdn_scale_at(1.02, tip.x, tip.y)],
            [NSValue valueWithCATransform3D:CATransform3DIdentity]
        ];
        pop.keyTimes = @[ @0, @0.68, @1 ];
        pop.timingFunctions = @[
            [CAMediaTimingFunction functionWithName:kCAMediaTimingFunctionEaseOut],
            [CAMediaTimingFunction functionWithName:kCAMediaTimingFunctionEaseInEaseOut]
        ];
        pop.duration = 0.26;
        [self.layer addAnimation:pop forKey:@"pop"];
        CABasicAnimation *fade = [CABasicAnimation animationWithKeyPath:@"opacity"];
        fade.fromValue = @0;
        fade.toValue = @1;
        fade.duration = 0.12;
        [self.layer addAnimation:fade forKey:@"appear"];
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
    [self syncAgeTimer];
    if (!panel.visible) [panel orderFrontRegardless];
    if (focusComment) {
        [panel makeKeyWindow];
        [panel makeFirstResponder:_comment];
    }
}
@end

void *mdn_panel_create(MDNCallback callback, const void *context, NSInteger mode) {
    BOOL island = mode == 1;
    BOOL windowMode = mode == 2;
    NSPanel *panel = [[MDNIslandPanel alloc] initWithContentRect:NSMakeRect(0, 0, 343, 59)
        styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    panel.becomesKeyOnlyIfNeeded = YES;
    panel.releasedWhenClosed = NO;
    panel.opaque = NO;
    panel.backgroundColor = NSColor.clearColor;
    panel.hidesOnDeactivate = NO;
    panel.hasShadow = YES;
    panel.level = NSStatusWindowLevel + (island || windowMode ? 1 : 0);
    panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
        NSWindowCollectionBehaviorFullScreenAuxiliary | NSWindowCollectionBehaviorIgnoresCycle;
    if (island) panel.collectionBehavior |= NSWindowCollectionBehaviorStationary;
    MDNToastView *view = [[MDNToastView alloc] initWithFrame:panel.contentView.bounds mode:mode];
    view.callback = callback;
    view.context = context;
    panel.contentView = view;
    return (__bridge_retained void *)panel;
}

void mdn_panel_watch(void *handle, bool follow, uint32_t width, uint32_t height, uint32_t delayMs) {
    NSPanel *panel = (__bridge NSPanel *)handle;
    MDNToastView *view = (MDNToastView *)panel.contentView;
    NSSize size = NSMakeSize(width, height);
    NSTimeInterval delay = delayMs / 1000.;
    if (!NSEqualSizes(view.triggerSize, size) || view.triggerDelay != delay || view.watchFollow != follow) {
        [view.wakeTimer invalidate];
        view.wakeTimer = nil;
        view.overTrigger = NO;
        view.watchFollow = follow;
        view.triggerSize = size;
        view.triggerDelay = delay;
        [NSObject cancelPreviousPerformRequestsWithTarget:view selector:@selector(beginHover) object:nil];
    }
    if (view.localMouse || !view.island || !view.callback) return;
    __weak MDNToastView *weak = view;
    view.globalMouse = [NSEvent addGlobalMonitorForEventsMatchingMask:NSEventMaskMouseMoved handler:^(__unused NSEvent *event) {
        [weak checkTrigger:NSEvent.mouseLocation];
    }];
    view.localMouse = [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskMouseMoved handler:^NSEvent *(NSEvent *event) {
        [weak checkTrigger:NSEvent.mouseLocation];
        return event;
    }];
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
    if (view.localMouse) [NSEvent removeMonitor:view.localMouse];
    if (view.globalMouse) [NSEvent removeMonitor:view.globalMouse];
    [view.wakeTimer invalidate];
    view.callback = NULL;
    [view hide];
    [panel close];
}
