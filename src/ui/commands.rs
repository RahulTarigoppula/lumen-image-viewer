//! Every user-facing action is a `Command`, so menus, keyboard shortcuts, the
//! toolbar and the command palette (Ctrl+K) all stay in sync.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    // General
    OpenFile,
    OpenFolder,
    CommandPalette,
    Settings,
    ShortcutsHelp,
    About,
    ToggleFullscreen,
    ToggleTheme,
    Exit,
    // Browser
    Refresh,
    GoUp,
    GoBack,
    GoForward,
    SelectAll,
    SelectNone,
    InvertSelection,
    CopyTo,
    MoveTo,
    Delete,
    Rename,
    NewFolder,
    AddFavorite,
    ShowInExplorer,
    /// Open the Windows share window for the files.
    Share,
    CopyPath,
    CutFiles,
    CopyFiles,
    PasteFiles,
    ThumbBigger,
    ThumbSmaller,
    ToggleDetails,
    TogglePreviewPane,
    FocusFilter,
    BatchConvert,
    BatchRename,
    ContactSheet,
    FindDuplicates,
    Slideshow,
    Compare,
    ToggleFlag,
    Rate(u8),
    Label(u8),
    ShowFlaggedOnly,
    OpenVideoMode,
    // Viewer
    OpenViewer,
    CloseViewer,
    NextImage,
    PrevImage,
    FirstImage,
    LastImage,
    ZoomIn,
    ZoomOut,
    ZoomActual,
    ZoomFit,
    CycleFit,
    RotateLeft,
    RotateRight,
    FlipHorizontal,
    FlipVertical,
    Crop,
    Resize,
    CanvasSize,
    AdjustColors,
    Levels,
    Curves,
    Sharpen,
    Blur,
    Effects,
    AutoEnhance,
    AddText,
    AddBorder,
    Watermark,
    FreeRotate,
    Undo,
    Redo,
    Save,
    SaveAs,
    CopyImage,
    PasteImage,
    SetWallpaper,
    Print,
    ToggleInfo,
    ToggleHistogram,
    ToggleMagnifier,
    ToggleFilmstrip,
    PlayPause,
    NextFrame,
    PrevFrame,
    /// Video in the viewer: a few seconds back / on.
    SeekBack,
    SeekForward,
    /// Video in the viewer: sound off / on.
    ToggleMute,
    OpenWithEditor,
    /// External editor number 2..=9 from Settings > External editors.
    OpenWithEditorN(u8),
    Properties,
    FitWidth,
    FitHeight,
    /// Open the photo's GPS position in OpenStreetMap.
    OpenGpsMap,
    /// Keep the zoom ratio when moving to the next image.
    ToggleLockZoom,
    EditComment,
    RemoveMetadata,
    ChangeDates,
    ExportXmp,
    CreateMultiPage,
    ImageStrip,
    CreateZip,
    DrawBoard,
    CloneStamp,
    HealingBrush,
    RedEye,
    BlurRegion,
    Selection,
    // Analysis (viewer, compare and video modes)
    /// Show or hide the Analysis panel.
    ToggleAnalysis,
    /// Run the selected local metrics.
    RunMetrics,
    /// Start a remote AI analysis (feature `ai`).
    #[cfg_attr(not(feature = "ai"), allow(dead_code))]
    RunAi,
    // Workbench (camera comparison projects)
    /// Pick a folder of captures and open it as a project.
    OpenProject,
    /// Open the browser's folder as a project, or go back to the open one.
    Workbench,
    /// Start a blind test in the open project.
    BlindTest,
    /// Measure the open project's captures.
    MeasureProject,
    /// Every EXIF tag of the image (or of every image in Compare).
    ShowExif,
    /// Capture features and all other metadata of the image(s).
    ShowMetadata,
    /// Capture summary, EXIF and encoding of many images as one CSV.
    ExportMetadataCsv,
    /// Pixel values under the pointer in the viewer.
    TogglePixelValues,
    /// Next inspect view (clipping, false color, peaking, channels).
    CycleInspect,
    /// Sharp (unsmoothed) pixels when zoomed in, in the viewer or Compare.
    ToggleSharpPixels,
    /// Select the flagged files in the browser.
    SelectFlagged,
    /// Type a folder path in the browser's address bar.
    FocusAddress,
    /// Read the text in the image (OCR) and put it on the clipboard.
    CopyImageText,
    /// Move the selected files one place earlier in the folder's custom order.
    MoveEarlier,
    /// Move the selected files one place later in the folder's custom order.
    MoveLater,
    /// The round report of the open project (title, branding, format).
    RoundReport,
    /// Company name, logo, accent color and footer of every report (the defaults).
    ReportBranding,
    // Compare (keys in the Compare and Blind test modes of the keymap)
    PanLeft,
    PanRight,
    PanUp,
    PanDown,
    ViewSideBySide,
    ViewSplit,
    ViewDifference,
    /// Split view: move the divider to one side.
    JumpDivider,
    /// Link or unlink zoom and pan of the panes.
    ToggleLink,
    SwapAB,
    /// Warp B-D onto A so the same scene content lines up.
    AlignToA,
    /// The camera info strip under each pane.
    ToggleCameraInfo,
    /// Brightness along a line in every pane.
    LineProfile,
    ToggleMarkup,
    ToggleReview,
    /// The comparison review as PowerPoint, PDF or a web page.
    ExportReport,
    /// Keep the image under the pointer, reject the others.
    KeepOnly,
    NextScene,
    PrevScene,
    ToggleScorecard,
    /// The shortcuts overlay of Compare.
    CompareHelp,
    VoteLeft,
    VoteRight,
    VoteSame,
    /// Browser: move the keyboard to the next part (address bar, folder tree, files).
    NextPane,
    /// Browser: move the keyboard to the previous part.
    PrevPane,
    // Slideshow (keys in the Slideshow mode of the keymap)
    SlideshowPause,
    /// A longer time per slide.
    SlideshowSlower,
    /// A shorter time per slide.
    SlideshowFaster,
    SlideshowCaption,
    SlideshowKenBurns,
    SlideshowShuffle,
    SlideshowLoop,
    /// Sound of videos in the slideshow on / off.
    SlideshowSound,
    /// The shortcuts overlay of the slideshow.
    SlideshowHelp,
}

use Command::*;

impl Command {
    pub fn label(self) -> String {
        match self {
            OpenFile => "Open file...".into(),
            OpenFolder => "Open folder...".into(),
            CommandPalette => "Command palette".into(),
            Settings => "Settings".into(),
            ShortcutsHelp => "Keyboard shortcuts".into(),
            About => "About Lumen".into(),
            ToggleFullscreen => "Toggle full screen".into(),
            ToggleTheme => "Toggle light / dark theme".into(),
            Exit => "Exit".into(),
            Refresh => "Refresh".into(),
            GoUp => "Go to parent folder".into(),
            GoBack => "Back".into(),
            GoForward => "Forward".into(),
            SelectAll => "Select all".into(),
            SelectNone => "Select none".into(),
            InvertSelection => "Invert selection".into(),
            CopyTo => "Copy to folder...".into(),
            MoveTo => "Move to folder...".into(),
            Delete => "Delete (to Recycle Bin)".into(),
            Rename => "Rename".into(),
            NewFolder => "New folder".into(),
            AddFavorite => "Add folder to favorites".into(),
            ShowInExplorer => "Show in Explorer".into(),
            Share => "Share...".into(),
            CopyPath => "Copy path".into(),
            CutFiles => "Cut files to clipboard".into(),
            CopyFiles => "Copy files to clipboard".into(),
            PasteFiles => "Paste files".into(),
            ThumbBigger => "Larger thumbnails".into(),
            ThumbSmaller => "Smaller thumbnails".into(),
            ToggleDetails => "Toggle details / thumbnails view".into(),
            TogglePreviewPane => "Toggle preview pane".into(),
            FocusFilter => "Filter files".into(),
            BatchConvert => "Batch convert / resize...".into(),
            BatchRename => "Batch rename...".into(),
            ContactSheet => "Create contact sheet...".into(),
            FindDuplicates => "Find duplicate & similar images...".into(),
            Slideshow => "Slideshow".into(),
            Compare => "Compare selected images".into(),
            ToggleFlag => "Flag / unflag".into(),
            Rate(0) => "Clear rating".into(),
            Rate(n) => format!("Rate {n} star{}", if n == 1 { "" } else { "s" }),
            Label(0) => "Clear color label".into(),
            Label(n) => format!("Color label: {}", crate::tags::LABEL_NAMES[n as usize % 6]),
            ShowFlaggedOnly => "Show flagged only".into(),
            OpenVideoMode => "Video mode (play & compare videos)".into(),
            OpenViewer => "View image".into(),
            CloseViewer => "Back to browser".into(),
            NextImage => "Next image".into(),
            PrevImage => "Previous image".into(),
            FirstImage => "First image".into(),
            LastImage => "Last image".into(),
            ZoomIn => "Zoom in".into(),
            ZoomOut => "Zoom out".into(),
            ZoomActual => "Actual size (100%)".into(),
            ZoomFit => "Fit to window".into(),
            CycleFit => "Cycle fit mode".into(),
            RotateLeft => "Rotate left".into(),
            RotateRight => "Rotate right".into(),
            FlipHorizontal => "Flip horizontal".into(),
            FlipVertical => "Flip vertical".into(),
            Crop => "Crop...".into(),
            Resize => "Resize / resample...".into(),
            CanvasSize => "Canvas size...".into(),
            AdjustColors => "Adjust colors...".into(),
            Levels => "Levels...".into(),
            Curves => "Curves...".into(),
            Sharpen => "Sharpen...".into(),
            Blur => "Blur...".into(),
            Effects => "Effects...".into(),
            AutoEnhance => "Auto enhance".into(),
            AddText => "Add text...".into(),
            AddBorder => "Add border / frame...".into(),
            Watermark => "Watermark...".into(),
            FreeRotate => "Straighten / free rotate...".into(),
            Undo => "Undo".into(),
            Redo => "Redo".into(),
            Save => "Save".into(),
            SaveAs => "Save as...".into(),
            CopyImage => "Copy image to clipboard".into(),
            PasteImage => "Paste image from clipboard".into(),
            SetWallpaper => "Set as desktop wallpaper".into(),
            Print => "Print...".into(),
            ToggleInfo => "Toggle info panel".into(),
            ToggleHistogram => "Toggle histogram".into(),
            ToggleMagnifier => "Toggle magnifier".into(),
            ToggleFilmstrip => "Toggle filmstrip".into(),
            PlayPause => "Play / pause video or animation".into(),
            NextFrame => "Next frame".into(),
            PrevFrame => "Previous frame".into(),
            SeekBack => "Video: back 5 seconds".into(),
            SeekForward => "Video: forward 5 seconds".into(),
            ToggleMute => "Video: mute / unmute".into(),
            OpenWithEditor => "Open in external editor".into(),
            OpenWithEditorN(n) => format!("Open in external editor {n}"),
            Properties => "File properties".into(),
            FitWidth => "Fit width".into(),
            FitHeight => "Fit height".into(),
            OpenGpsMap => "Show GPS location on map".into(),
            ToggleLockZoom => "Lock zoom ratio".into(),
            EditComment => "Edit comment / description...".into(),
            RemoveMetadata => "Remove metadata...".into(),
            ChangeDates => "Change dates...".into(),
            ExportXmp => "Export ratings to XMP sidecars".into(),
            CreateMultiPage => "Create multi-page file (PDF/TIFF/GIF)...".into(),
            ImageStrip => "Join images (strip)...".into(),
            CreateZip => "Create ZIP archive...".into(),
            DrawBoard => "Draw board...".into(),
            CloneStamp => "Clone stamp...".into(),
            HealingBrush => "Healing brush...".into(),
            RedEye => "Red-eye removal...".into(),
            BlurRegion => "Blur / pixelate region...".into(),
            Selection => "Selection...".into(),
            ToggleAnalysis => "Toggle analysis panel".into(),
            RunMetrics => "Run analysis metrics".into(),
            RunAi => "Run AI review".into(),
            OpenProject => "Open camera comparison project...".into(),
            Workbench => "Workbench: compare devices in this folder".into(),
            BlindTest => "Blind test (project)".into(),
            MeasureProject => "Measure every capture (project)".into(),
            ShowExif => "EXIF data".into(),
            ShowMetadata => "Metadata and capture features".into(),
            ExportMetadataCsv => "Export metadata of images as CSV".into(),
            TogglePixelValues => "Pixel values under the pointer".into(),
            CycleInspect => "Inspect view: clipping, false color, peaking, channels, gain map".into(),
            ToggleSharpPixels => "Sharp pixels when zoomed in".into(),
            SelectFlagged => "Select flagged files".into(),
            FocusAddress => "Type a folder path".into(),
            CopyImageText => "Copy text in image (OCR)".into(),
            MoveEarlier => "Move earlier (custom order)".into(),
            MoveLater => "Move later (custom order)".into(),
            RoundReport => "Round report (project)...".into(),
            ReportBranding => "Report branding...".into(),
            PanLeft => "Pan left".into(),
            PanRight => "Pan right".into(),
            PanUp => "Pan up".into(),
            PanDown => "Pan down".into(),
            ViewSideBySide => "View: side by side".into(),
            ViewSplit => "View: split".into(),
            ViewDifference => "View: difference".into(),
            JumpDivider => "Split: jump the divider".into(),
            ToggleLink => "Link zoom & pan".into(),
            SwapAB => "Swap A and B".into(),
            AlignToA => "Align to A (match field of view)".into(),
            ToggleCameraInfo => "Camera info strip".into(),
            LineProfile => "Line profile".into(),
            ToggleMarkup => "Mark up".into(),
            ToggleReview => "Review panel".into(),
            ExportReport => "Export review report...".into(),
            KeepOnly => "Keep this image, reject the others".into(),
            NextScene => "Next scene (project)".into(),
            PrevScene => "Previous scene (project)".into(),
            ToggleScorecard => "Scorecard (project)".into(),
            CompareHelp => "Compare shortcuts".into(),
            VoteLeft => "Blind test: left is better".into(),
            VoteRight => "Blind test: right is better".into(),
            VoteSame => "Blind test: about the same".into(),
            NextPane => "Next pane: address bar, folders, files".into(),
            PrevPane => "Previous pane".into(),
            SlideshowPause => "Slideshow: pause / resume".into(),
            SlideshowSlower => "Slideshow: longer time per picture".into(),
            SlideshowFaster => "Slideshow: shorter time per picture".into(),
            SlideshowCaption => "Slideshow: caption on / off".into(),
            SlideshowKenBurns => "Slideshow: slow pan and zoom".into(),
            SlideshowShuffle => "Slideshow: shuffle".into(),
            SlideshowLoop => "Slideshow: loop".into(),
            SlideshowSound => "Slideshow: sound of videos on / off".into(),
            SlideshowHelp => "Slideshow shortcuts".into(),
        }
    }

    /// Shortcut text for menus and help, generated from the active keymap
    /// (bindings of the current mode first, then global ones).
    pub fn shortcut(self) -> String {
        crate::ui::keymap::shortcut_text(self)
    }

    pub fn icon(self) -> &'static str {
        use crate::ui::icons as I;
        match self {
            OpenFile => I::FILE_IMAGE,
            OpenFolder => I::FOLDER_OPEN,
            CommandPalette => I::COMMAND,
            Settings => I::GEAR_SIX,
            ShortcutsHelp => I::KEYBOARD,
            About => I::INFO,
            ToggleFullscreen => I::CORNERS_OUT,
            ToggleTheme => I::CIRCLE_HALF,
            Exit => I::SIGN_OUT,
            Refresh => I::ARROW_CLOCKWISE,
            GoUp => I::ARROW_UP,
            GoBack => I::ARROW_LEFT,
            GoForward => I::ARROW_RIGHT,
            SelectAll => I::CHECK_SQUARE,
            SelectNone => I::SQUARE,
            InvertSelection => I::SWAP,
            CopyTo => I::COPY,
            MoveTo => I::FOLDER_SIMPLE_DASHED,
            Delete => I::TRASH,
            Rename => I::PENCIL_SIMPLE,
            NewFolder => I::FOLDER_PLUS,
            AddFavorite => I::STAR,
            ShowInExplorer => I::FOLDER_OPEN,
            Share => I::SHARE_NETWORK,
            CopyPath => I::LINK,
            CutFiles => I::SCISSORS,
            CopyFiles => I::COPY,
            PasteFiles => I::CLIPBOARD,
            ThumbBigger => I::MAGNIFYING_GLASS_PLUS,
            ThumbSmaller => I::MAGNIFYING_GLASS_MINUS,
            ToggleDetails => I::LIST_DASHES,
            TogglePreviewPane => I::SIDEBAR_SIMPLE,
            FocusFilter => I::FUNNEL,
            BatchConvert => I::STACK,
            BatchRename => I::TEXTBOX,
            ContactSheet => I::GRID_NINE,
            FindDuplicates => I::COPY_SIMPLE,
            Slideshow => I::PLAY_CIRCLE,
            Compare => I::COLUMNS,
            ToggleFlag => I::FLAG,
            Rate(_) => I::STAR,
            Label(_) => I::TAG,
            ShowFlaggedOnly => I::FLAG_PENNANT,
            OpenVideoMode => I::FILM_STRIP,
            OpenViewer => I::IMAGE,
            CloseViewer => I::SQUARES_FOUR,
            NextImage => I::CARET_RIGHT,
            PrevImage => I::CARET_LEFT,
            FirstImage => I::CARET_LINE_LEFT,
            LastImage => I::CARET_LINE_RIGHT,
            ZoomIn => I::MAGNIFYING_GLASS_PLUS,
            ZoomOut => I::MAGNIFYING_GLASS_MINUS,
            ZoomActual => I::NUMBER_SQUARE_ONE,
            ZoomFit => I::ARROWS_IN,
            CycleFit => I::FRAME_CORNERS,
            RotateLeft => I::ARROW_COUNTER_CLOCKWISE,
            RotateRight => I::ARROW_CLOCKWISE,
            FlipHorizontal => I::FLIP_HORIZONTAL,
            FlipVertical => I::FLIP_VERTICAL,
            Crop => I::CROP,
            Resize => I::RESIZE,
            CanvasSize => I::BOUNDING_BOX,
            AdjustColors => I::SLIDERS_HORIZONTAL,
            Levels => I::CHART_BAR,
            Curves => I::BEZIER_CURVE,
            Sharpen => I::DIAMOND,
            Blur => I::DROP,
            Effects => I::MAGIC_WAND,
            AutoEnhance => I::SPARKLE,
            AddText => I::TEXT_T,
            AddBorder => I::FRAME_CORNERS,
            Watermark => I::STAMP,
            FreeRotate => I::ANGLE,
            Undo => I::ARROW_U_UP_LEFT,
            Redo => I::ARROW_U_UP_RIGHT,
            Save => I::FLOPPY_DISK,
            SaveAs => I::FLOPPY_DISK_BACK,
            CopyImage => I::COPY,
            PasteImage => I::CLIPBOARD_TEXT,
            SetWallpaper => I::MONITOR,
            Print => I::PRINTER,
            ToggleInfo => I::INFO,
            ToggleHistogram => I::CHART_BAR,
            ToggleMagnifier => I::MAGNIFYING_GLASS,
            ToggleFilmstrip => I::FILM_STRIP,
            PlayPause => I::PLAY_PAUSE,
            NextFrame => I::SKIP_FORWARD,
            PrevFrame => I::SKIP_BACK,
            SeekBack => I::REWIND,
            SeekForward => I::FAST_FORWARD,
            ToggleMute => I::SPEAKER_SLASH,
            OpenWithEditor | OpenWithEditorN(_) => I::ARROW_SQUARE_OUT,
            Properties => I::FILE_TEXT,
            FitWidth => I::ARROWS_OUT_LINE_HORIZONTAL,
            FitHeight => I::ARROWS_OUT_LINE_VERTICAL,
            OpenGpsMap => I::MAP_PIN,
            ToggleLockZoom => I::LOCK_SIMPLE,
            EditComment => I::NOTE_PENCIL,
            RemoveMetadata => I::ERASER,
            ChangeDates => I::CALENDAR,
            ExportXmp => I::EXPORT,
            CreateMultiPage => I::FILES,
            ImageStrip => I::COLUMNS,
            CreateZip => I::FILE_ZIP,
            DrawBoard => I::SCRIBBLE,
            CloneStamp => I::COPY,
            HealingBrush => I::BANDAIDS,
            RedEye => I::EYE,
            BlurRegion => I::DOTS_NINE,
            Selection => I::SELECTION,
            ToggleAnalysis => I::CHART_LINE,
            RunMetrics => I::GAUGE,
            RunAi => I::SPARKLE,
            OpenProject => I::FLASK,
            Workbench => I::FLASK,
            BlindTest => I::EYE_SLASH,
            MeasureProject => I::GAUGE,
            ShowExif => I::APERTURE,
            ShowMetadata => I::FILE_MAGNIFYING_GLASS,
            ExportMetadataCsv => I::FILE_CSV,
            TogglePixelValues => I::EYEDROPPER,
            CycleInspect => I::EYE,
            ToggleSharpPixels => I::CHECKERBOARD,
            SelectFlagged => I::FLAG,
            FocusAddress => I::TEXTBOX,
            CopyImageText => I::SCAN,
            MoveEarlier => I::ARROW_LEFT,
            MoveLater => I::ARROW_RIGHT,
            RoundReport => I::PRESENTATION_CHART,
            ReportBranding => I::PAINT_BRUSH,
            PanLeft => I::ARROW_LEFT,
            PanRight => I::ARROW_RIGHT,
            PanUp => I::ARROW_UP,
            PanDown => I::ARROW_DOWN,
            ViewSideBySide => I::COLUMNS,
            ViewSplit => I::SQUARE_SPLIT_HORIZONTAL,
            ViewDifference => I::SUBTRACT_SQUARE,
            JumpDivider => I::ARROWS_HORIZONTAL,
            ToggleLink => I::LINK,
            SwapAB => I::ARROWS_LEFT_RIGHT,
            AlignToA => I::FRAME_CORNERS,
            ToggleCameraInfo => I::CAMERA,
            LineProfile => I::CHART_LINE_UP,
            ToggleMarkup => I::PENCIL_SIMPLE_LINE,
            ToggleReview => I::CHAT_TEXT,
            ExportReport => I::EXPORT,
            KeepOnly => I::CHECK_CIRCLE,
            NextScene => I::CARET_RIGHT,
            PrevScene => I::CARET_LEFT,
            ToggleScorecard => I::LIST_CHECKS,
            CompareHelp => I::QUESTION,
            VoteLeft => I::ARROW_FAT_LEFT,
            VoteRight => I::ARROW_FAT_RIGHT,
            VoteSame => I::EQUALS,
            NextPane => I::ARROW_SQUARE_RIGHT,
            PrevPane => I::ARROW_SQUARE_LEFT,
            SlideshowPause => I::PLAY_PAUSE,
            SlideshowSlower => I::PLUS,
            SlideshowFaster => I::MINUS,
            SlideshowCaption => I::CLOSED_CAPTIONING,
            SlideshowKenBurns => I::FRAME_CORNERS,
            SlideshowShuffle => I::SHUFFLE,
            SlideshowLoop => I::REPEAT,
            SlideshowSound => I::SPEAKER_HIGH,
            SlideshowHelp => I::QUESTION,
        }
    }

    /// Image editing commands in menu order, in groups (the viewer's Edit
    /// pop-out panel and context menu). The palette lists them from here too,
    /// so a new tool shows up everywhere at once.
    pub const EDIT_GROUPS: [&'static [Command]; 5] = [
        &[RotateLeft, RotateRight, FlipHorizontal, FlipVertical, FreeRotate],
        &[Crop, Resize, CanvasSize],
        &[AutoEnhance, AdjustColors, Levels, Curves, Sharpen, Blur, Effects],
        &[AddText, AddBorder, Watermark],
        &[DrawBoard, CloneStamp, HealingBrush, RedEye, BlurRegion, Selection],
    ];

    /// Commands listed in the palette.
    pub fn palette() -> Vec<Command> {
        let mut v = vec![
            OpenFile, OpenFolder, Settings, ShortcutsHelp, About, ToggleFullscreen, ToggleTheme, Refresh, GoUp, GoBack,
            GoForward, SelectAll, SelectNone, InvertSelection, CopyTo, MoveTo, Delete, Rename, NewFolder, AddFavorite,
            ShowInExplorer, Share, CopyPath, CutFiles, CopyFiles, PasteFiles, ThumbBigger, ThumbSmaller, ToggleDetails, TogglePreviewPane, FocusFilter,
            BatchConvert, BatchRename, ContactSheet, FindDuplicates, Slideshow, Compare, ToggleFlag, ShowFlaggedOnly,
            OpenVideoMode, OpenViewer, CloseViewer, NextImage, PrevImage, FirstImage, LastImage, ZoomIn, ZoomOut,
            ZoomActual, ZoomFit, CycleFit,
        ];
        v.extend(Self::EDIT_GROUPS.iter().flat_map(|g| g.iter().copied()));
        v.extend([
            Undo, Redo, Save, SaveAs, CopyImage, PasteImage, SetWallpaper, Print, ToggleInfo,
            ToggleHistogram, ToggleMagnifier, ToggleFilmstrip, PlayPause, SeekBack, SeekForward, ToggleMute, OpenWithEditor, Properties, FitWidth,
            FitHeight, OpenGpsMap, ToggleLockZoom, EditComment, RemoveMetadata, ChangeDates, ExportXmp,
            CreateMultiPage, ImageStrip, CreateZip, ToggleAnalysis, RunMetrics, OpenProject, Workbench, BlindTest, MeasureProject, ShowExif, ShowMetadata, ExportMetadataCsv, TogglePixelValues, CycleInspect, ToggleSharpPixels, SelectFlagged, FocusAddress, CopyImageText, MoveEarlier, MoveLater,
            RoundReport, ReportBranding,
        ]);
        // Compare's own commands (the palette offers them only in Compare).
        v.extend(Self::COMPARE);
        #[cfg(feature = "ai")]
        v.push(RunAi);
        v.push(Exit);
        for n in 0..=5 {
            v.push(Rate(n));
        }
        for n in 0..=5 {
            v.push(Label(n));
        }
        v
    }

    /// Commands that act on Compare only, in menu order.
    pub const COMPARE: [Command; 24] = [
        ViewSideBySide, ViewSplit, ViewDifference, JumpDivider, ToggleLink, SwapAB, AlignToA, ToggleCameraInfo, LineProfile, ToggleMarkup, ToggleReview, ExportReport, KeepOnly, PanLeft,
        PanRight, PanUp, PanDown, PrevScene, NextScene, ToggleScorecard, CompareHelp, VoteLeft, VoteRight, VoteSame,
    ];

    /// Commands that act on the slideshow only (its keys; not in the palette).
    pub const SLIDESHOW: [Command; 9] = [SlideshowPause, SlideshowSlower, SlideshowFaster, SlideshowCaption, SlideshowKenBurns, SlideshowShuffle, SlideshowLoop, SlideshowSound, SlideshowHelp];

    /// Every command, including each numbered variant (keymap editor, dev hook).
    pub fn all() -> Vec<Command> {
        let mut v = vec![
            OpenFile, OpenFolder, CommandPalette, Settings, ShortcutsHelp, About, ToggleFullscreen, ToggleTheme, Exit,
            Refresh, GoUp, GoBack, GoForward, SelectAll, SelectNone, InvertSelection, CopyTo, MoveTo, Delete, Rename,
            NewFolder, AddFavorite, ShowInExplorer, Share, CopyPath, CutFiles, CopyFiles, PasteFiles, ThumbBigger, ThumbSmaller,
            ToggleDetails, TogglePreviewPane, FocusFilter, BatchConvert, BatchRename, ContactSheet, FindDuplicates,
            Slideshow, Compare, ToggleFlag,
        ];
        v.extend((0..=5).map(Rate));
        v.extend((0..=5).map(Label));
        v.extend([
            ShowFlaggedOnly, OpenVideoMode, OpenViewer, CloseViewer, NextImage, PrevImage, FirstImage, LastImage, ZoomIn,
            ZoomOut, ZoomActual, ZoomFit, CycleFit, FitWidth, FitHeight, ToggleLockZoom, RotateLeft, RotateRight, FlipHorizontal,
            FlipVertical, Crop, Resize, CanvasSize, AdjustColors, Levels, Curves, Sharpen, Blur, Effects, AutoEnhance,
            AddText, AddBorder, Watermark, FreeRotate, DrawBoard, CloneStamp, HealingBrush, RedEye, BlurRegion, Selection, Undo, Redo, Save, SaveAs, CopyImage, PasteImage, SetWallpaper,
            Print, ToggleInfo, ToggleHistogram, ToggleMagnifier, ToggleFilmstrip, PlayPause, NextFrame, PrevFrame,
            SeekBack, SeekForward, ToggleMute, OpenWithEditor,
        ]);
        v.extend((2..=9).map(OpenWithEditorN));
        v.extend([Properties, OpenGpsMap, EditComment, RemoveMetadata, ChangeDates, ExportXmp, CreateMultiPage, ImageStrip, CreateZip]);
        v.extend([ToggleAnalysis, RunMetrics, OpenProject, Workbench, BlindTest, MeasureProject, ShowExif, ShowMetadata, ExportMetadataCsv, TogglePixelValues, CycleInspect, ToggleSharpPixels, SelectFlagged, FocusAddress, CopyImageText, MoveEarlier, MoveLater]);
        v.extend([RoundReport, ReportBranding]);
        v.extend(Self::COMPARE);
        v.extend([NextPane, PrevPane]);
        v.extend(Self::SLIDESHOW);
        #[cfg(feature = "ai")]
        v.push(RunAi);
        v
    }

    /// Stable identifier used in settings.json and by the dev hook, e.g. `ZoomIn` or `Rate(3)`.
    pub fn id(self) -> String {
        format!("{self:?}")
    }

    pub fn from_id(id: &str) -> Option<Command> {
        Command::all().into_iter().find(|c| c.id() == id)
    }
}
