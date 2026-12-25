#import "HistoryCell.h"

static NSString *summary(NSDictionary *item) {
    NSMutableArray *parts = [NSMutableArray array];
    if ([item[@"status"] length])
        [parts addObject:item[@"status"]];
    NSNumber *progress = item[@"progress"];
    if ([progress isKindOfClass:NSNumber.class])
        [parts addObject:[NSString stringWithFormat:@"%.0f%%", progress.doubleValue * 100]];
    NSString *source = [item[@"source"] length] ? item[@"source"] : item[@"group"];
    if (source.length && ![source isEqualToString:@"通知"])
        [parts addObject:source];
    if (!parts.count && [item[@"detail"] length])
        [parts addObject:item[@"detail"]];
    return [parts componentsJoinedByString:@" · "];
}

static void appendLinkedText(NSMutableAttributedString *text, NSString *raw, NSFont *font, NSColor *color) {
    NSDictionary *plain = @{ NSFontAttributeName : font, NSForegroundColorAttributeName : color };
    if (!raw.length)
        return;
    static NSRegularExpression *regex;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        regex = [NSRegularExpression
            regularExpressionWithPattern:@"\\[([^\\]]+)\\]\\(([^)\\s]+)\\)|(https?://[^\\s]+)"
                                 options:0
                                   error:nil];
    });
    NSUInteger last = 0;
    for (NSTextCheckingResult *match in [regex matchesInString:raw options:0 range:NSMakeRange(0, raw.length)]) {
        if (match.range.location > last)
            [text appendAttributedString:
                      [[NSAttributedString alloc]
                          initWithString:[raw substringWithRange:NSMakeRange(last, match.range.location - last)]
                              attributes:plain]];
        NSString *label = nil, *url = nil;
        if ([match rangeAtIndex:1].location != NSNotFound) {
            label = [raw substringWithRange:[match rangeAtIndex:1]];
            url = [raw substringWithRange:[match rangeAtIndex:2]];
        } else {
            label = url = [raw substringWithRange:[match rangeAtIndex:3]];
        }
        NSURL *target = [NSURL URLWithString:url];
        if (target) {
            NSMutableDictionary *attrs = [plain mutableCopy];
            attrs[NSLinkAttributeName] = target;
            attrs[NSForegroundColorAttributeName] = NSColor.linkColor;
            [text appendAttributedString:[[NSAttributedString alloc] initWithString:label attributes:attrs]];
        } else {
            [text appendAttributedString:[[NSAttributedString alloc] initWithString:label attributes:plain]];
        }
        last = NSMaxRange(match.range);
    }
    if (last < raw.length)
        [text appendAttributedString:
                  [[NSAttributedString alloc] initWithString:[raw substringFromIndex:last] attributes:plain]];
}

@implementation MDNHistoryCell {
    NSTextField *_time, *_summary;
    NSProgressIndicator *_progress;
    NSView *_unread;
}
- (instancetype)initWithFrame:(NSRect)frame {
    if (!(self = [super initWithFrame:frame]))
        return nil;
    self.identifier = @"row";
    _unread = [[NSView alloc] initWithFrame:NSMakeRect(7, 28, 6, 6)];
    _unread.wantsLayer = YES;
    _unread.layer.cornerRadius = 3;
    [_unread setAccessibilityElement:NO];
    [self addSubview:_unread];
    NSImageView *icon = [[NSImageView alloc] initWithFrame:NSMakeRect(16, 30, 16, 18)];
    [icon setAccessibilityElement:NO];
    [self addSubview:icon];
    self.imageView = icon;
    NSTextField *title = [NSTextField labelWithString:@""];
    title.frame = NSMakeRect(36, 31, 184, 20);
    title.autoresizingMask = NSViewWidthSizable;
    title.lineBreakMode = NSLineBreakByTruncatingTail;
    [title setAccessibilityElement:NO];
    [self addSubview:title];
    self.textField = title;
    _time = [NSTextField labelWithString:@""];
    _time.frame = NSMakeRect(222, 32, 80, 18);
    _time.autoresizingMask = NSViewMinXMargin;
    _time.alignment = NSTextAlignmentRight;
    _time.font = [NSFont monospacedDigitSystemFontOfSize:11 weight:NSFontWeightRegular];
    _time.textColor = NSColor.secondaryLabelColor;
    [_time setAccessibilityElement:NO];
    [self addSubview:_time];
    _summary = [NSTextField labelWithString:@""];
    _summary.frame = NSMakeRect(36, 11, 266, 18);
    _summary.autoresizingMask = NSViewWidthSizable;
    _summary.font = [NSFont systemFontOfSize:12];
    _summary.textColor = NSColor.secondaryLabelColor;
    _summary.lineBreakMode = NSLineBreakByTruncatingTail;
    [_summary setAccessibilityElement:NO];
    [self addSubview:_summary];
    _progress = [[NSProgressIndicator alloc] initWithFrame:NSMakeRect(36, 2, 266, 6)];
    _progress.autoresizingMask = NSViewWidthSizable;
    _progress.controlSize = NSControlSizeSmall;
    _progress.indeterminate = NO;
    _progress.maxValue = 1;
    [_progress setAccessibilityLabel:@"任务进度"];
    [self addSubview:_progress];
    return self;
}
- (void)viewDidChangeEffectiveAppearance {
    [super viewDidChangeEffectiveAppearance];
    [self.effectiveAppearance performAsCurrentDrawingAppearance:^{
        self->_unread.layer.backgroundColor = NSColor.controlAccentColor.CGColor;
    }];
}
- (void)displayItem:(NSDictionary *)item {
    BOOL unread = ![item[@"read"] boolValue];
    BOOL failed = [item[@"undelivered"] boolValue] || [item[@"retry"] boolValue] ||
                  [item[@"state"] isEqual:@"failed"] || [item[@"state"] isEqual:@"interrupted"];
    NSString *symbol = [item[@"pinned"] boolValue] ? @"pin.fill"
                       : failed ? @"exclamationmark.triangle"
                       : [item[@"pending"] boolValue] ? @"hand.raised"
                       : [item[@"reminder"] boolValue] ? @"clock"
                                                      : nil;
    self.imageView.image =
        symbol ? [NSImage imageWithSystemSymbolName:symbol accessibilityDescription:nil] : nil;
    self.imageView.contentTintColor = failed ? NSColor.systemOrangeColor : NSColor.controlAccentColor;
    _unread.hidden = !unread;
    [self.effectiveAppearance performAsCurrentDrawingAppearance:^{
        self->_unread.layer.backgroundColor = NSColor.controlAccentColor.CGColor;
    }];
    self.textField.stringValue = item[@"title"];
    self.textField.font =
        [NSFont systemFontOfSize:13 weight:unread ? NSFontWeightSemibold : NSFontWeightRegular];
    _time.stringValue = item[@"time"] ?: @"";
    _summary.stringValue = summary(item);
    _progress.hidden = ![item[@"progress"] isKindOfClass:NSNumber.class];
    if (!_progress.hidden)
        _progress.doubleValue = [item[@"progress"] doubleValue];
    NSString *source = item[@"source"];
    self.toolTip = [NSString
        stringWithFormat:@"%@%@%@%@%@ · %@", [item[@"pinned"] boolValue] ? @"置顶 · " : @"",
                         unread ? @"未读 · " : @"", self.textField.stringValue,
                         source.length && ![source isEqualToString:@"通知"] ? [@" · " stringByAppendingString:source] : @"",
                         [item[@"time"] length] ? [@" · " stringByAppendingString:item[@"time"]] : @"",
                         _summary.stringValue];
    [self setAccessibilityLabel:self.toolTip];
}
@end

NSAttributedString *historyDetail(NSDictionary *item) {
    NSMutableAttributedString *text = [NSMutableAttributedString new];
    void (^append)(NSString *, NSFont *, NSColor *) = ^(NSString *str, NSFont *font, NSColor *color) {
        [text appendAttributedString:[[NSAttributedString alloc] initWithString:str
            attributes:@{ NSFontAttributeName : font, NSForegroundColorAttributeName : color }]];
    };
    append(item[@"title"], [NSFont systemFontOfSize:19 weight:NSFontWeightSemibold], NSColor.labelColor);
    NSMutableArray *meta = [NSMutableArray array];
    NSString *summaryText = summary(item);
    for (NSString *part in [summaryText componentsSeparatedByString:@" · "])
        if (part.length && ![meta containsObject:part])
            [meta addObject:part];
    for (NSString *part in [item[@"detail"] componentsSeparatedByString:@" · "])
        if (part.length && ![meta containsObject:part])
            [meta addObject:part];
    if ([item[@"urgency"] isEqual:@"critical"] && ![meta containsObject:@"紧急"])
        [meta insertObject:@"紧急" atIndex:0];
    else if ([item[@"urgency"] isEqual:@"low"] && ![meta containsObject:@"低优先级"])
        [meta addObject:@"低优先级"];
    NSArray *tags = [item[@"tags"] isKindOfClass:NSArray.class] ? item[@"tags"] : @[];
    for (NSString *tag in tags)
        if (tag.length) {
            NSString *piece = [@"#" stringByAppendingString:tag];
            if (![meta containsObject:piece])
                [meta addObject:piece];
        }
    if ([item[@"time"] length]) {
        NSString *piece = item[@"time"];
        if (![meta containsObject:piece])
            [meta addObject:piece];
    }
    if (meta.count)
        append([@"\n" stringByAppendingString:[meta componentsJoinedByString:@" · "]],
               [NSFont systemFontOfSize:13], NSColor.secondaryLabelColor);
    NSFont *body = [NSFont systemFontOfSize:14];
    if ([item[@"blocks"] count]) {
        for (NSDictionary *block in item[@"blocks"]) {
            BOOL code = [block[@"code"] boolValue];
            NSFont *font = code ? [NSFont monospacedSystemFontOfSize:13 weight:NSFontWeightRegular] : body;
            [text appendAttributedString:[[NSAttributedString alloc] initWithString:@"\n\n"
                                                                         attributes:@{ NSFontAttributeName : body }]];
            if (code) {
                append(block[@"text"], font, NSColor.labelColor);
            } else {
                appendLinkedText(text, block[@"text"] ?: @"", font, NSColor.labelColor);
            }
        }
    } else if ([item[@"markdown"] length]) {
        [text appendAttributedString:[[NSAttributedString alloc] initWithString:@"\n\n"
                                                                     attributes:@{ NSFontAttributeName : body }]];
        appendLinkedText(text, item[@"markdown"], body, NSColor.labelColor);
    }
    if ([item[@"result"] length])
        append([@"\n\n" stringByAppendingString:item[@"result"]],
               [NSFont systemFontOfSize:13 weight:NSFontWeightMedium], NSColor.labelColor);
    return text;
}
