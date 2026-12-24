pub mod capture;
pub mod compress;
pub mod list;
pub mod live_cover;
pub mod matching;
pub mod posters;
pub mod stills;
pub mod stream;
pub mod thumbnails;
mod trashing;

pub use list::{list_all_screenshots, list_screenshots, GameQuery, Screenshot, ScreenshotsResult, IMAGE_EXTENSIONS, REPLAYS_FOLDER};
pub use matching::{pick_screenshot_folder, score_screenshot_folder, FolderMatch};
pub use posters::{is_video, Poster};
pub use thumbnails::{CacheInfo, ThumbnailCache, THUMB_HEIGHT, THUMB_WIDTH};
pub use trashing::{trash_screenshot, trash_screenshot_in, TrashError};
