-- Synthetic, reduced Galaxy 2.x tables. No account credentials or real products.
CREATE TABLE LibraryReleases (id INTEGER PRIMARY KEY, userId INT64, releaseKey TEXT);
CREATE TABLE LicensedReleases (libraryId INTEGER UNIQUE, isOwned BOOLEAN);
CREATE TABLE ReleaseProperties (releaseKey TEXT, isDlc INTEGER, isVisibleInLibrary INTEGER);
CREATE TABLE GamePieceTypes (id INTEGER PRIMARY KEY, type TEXT);
CREATE TABLE GamePieces (releaseKey TEXT, gamePieceTypeId INTEGER, userId INT64, value TEXT);
CREATE TABLE GameTimes (userId INT64, releaseKey TEXT, minutesInGame INTEGER);
CREATE TABLE LastPlayedDates (userId INT64, gameReleaseKey TEXT, lastPlayedDate TEXT);
CREATE TABLE ProductPurchaseDates (gameReleaseKey TEXT, userId INT64, purchaseDate TEXT, addedDate TEXT);
CREATE TABLE UserReleaseProperties (userId INT64, releaseKey TEXT, isHidden BOOLEAN);
CREATE TABLE UserReleaseTags (userId INT64, releaseKey TEXT, tag TEXT);
CREATE TABLE InstalledBaseProducts (productId INTEGER, installationPath TEXT);
CREATE TABLE ProductsToReleaseKeys (externalId INTEGER, gogId INTEGER, releaseKey TEXT);
CREATE TABLE Platforms (id INTEGER PRIMARY KEY, name TEXT);
CREATE TABLE InstalledExternalProducts (id INTEGER PRIMARY KEY, platformId INTEGER, productId TEXT);
CREATE TABLE PlayTasks (id INTEGER PRIMARY KEY, gameReleaseKey TEXT, userId INT64, isPrimary BOOLEAN);
CREATE TABLE PlayTaskLaunchParameters (playTaskId INTEGER, executablePath TEXT, commandLineArgs TEXT);
CREATE TABLE WebCache (id INTEGER PRIMARY KEY, userId INT64, releaseKey TEXT);
CREATE TABLE WebCacheResourceTypes (id INTEGER PRIMARY KEY, type TEXT);
CREATE TABLE WebCacheResources (webCacheId INTEGER, webCacheResourceTypeId INTEGER, filename TEXT);

INSERT INTO LibraryReleases VALUES
    (1, 70000000000000001, 'gog_1900000001'),
    (2, 70000000000000001, 'gog_1900000002'),
    (3, 70000000000000001, 'gog_1900000003'),
    (4, 70000000000000001, 'gog_1900000004'),
    (5, 70000000000000001, 'gog_1900000005'),
    (6, 70000000000000001, 'generic_51000000000000006'),
    (7, 70000000000000001, 'steam_9800101'),
    (8, 70000000000000001, 'epic_PaperAtlas'),
    (9, 70000000000000001, 'gog_1900000009'),
    (10, 70000000000000001, 'gog_1900000010'),
    (11, 70000000000000001, 'gog_1900000011');
INSERT INTO LicensedReleases VALUES (1,1),(2,1),(3,1),(4,1),(5,1),(7,1),(8,1),(9,1),(10,0),(11,1);
INSERT INTO ReleaseProperties VALUES ('gog_1900000009',1,1),('gog_1900000011',0,0);
INSERT INTO GamePieceTypes VALUES (7,'title'),(21,'originalTitle'),(59,'myRating'),(91,'meta'),(17,'summary'),(42,'dlcs');
INSERT INTO GamePieces VALUES
    ('gog_1900000001',21,NULL,'{"title":"Amber Horizon Classic"}'),
    ('gog_1900000001',7,70000000000000001,'{"title":"Amber Horizon","isModifiedByUser":true}'),
    ('gog_1900000001',59,70000000000000001,'{"myRating":5}'),
    ('gog_1900000001',91,NULL,'{"developers":["Meridian Works"],"genres":["Adventure","Exploration"],"releaseDate":1663200000}'),
    ('gog_1900000001',17,NULL,'{"summary":"Sail between floating islands at sunset. Chart the last trade winds, repair the beacons and guide a lost airship home."}'),
    ('gog_1900000002',7,NULL,'{"title":"Boreal Signal"}'),
    ('gog_1900000002',59,70000000000000001,'{"myRating":4}'),
    ('gog_1900000003',7,NULL,'{"title":"Clockwork Harbor"}'),
    ('gog_1900000004',7,NULL,'{"title":"Dusk Relay"}'),
    ('gog_1900000005',7,NULL,'{"title":"Ember Archive"}'),
    ('generic_51000000000000006',7,70000000000000001,'{"title":"Fallow Skies"}'),
    ('steam_9800101',7,NULL,'{"title":"Glass Frontier"}'),
    ('epic_PaperAtlas',7,NULL,'{"title":"Hollow Atlas"}'),
    ('gog_1900000009',7,NULL,'{"title":"Amber Horizon DLC"}'),
    ('gog_1900000010',7,NULL,'{"title":"Expired license"}'),
    ('gog_1900000011',7,NULL,'{"title":"Not a library item"}'),
    ('gog_1900000012',7,NULL,'{"title":"Store preview only"}');
INSERT INTO GameTimes VALUES
    (70000000000000001,'gog_1900000001',1487),
    (70000000000000001,'gog_1900000002',95),
    (70000000000000001,'gog_1900000003',48),
    (70000000000000001,'gog_1900000004',416),
    (70000000000000001,'generic_51000000000000006',74),
    (70000000000000001,'steam_9800101',182);
INSERT INTO LastPlayedDates VALUES
    (70000000000000001,'gog_1900000001','2026-11-21 19:32:05'),
    (70000000000000001,'gog_1900000002','2026-10-12 12:34:00');
INSERT INTO ProductPurchaseDates VALUES
    ('gog_1900000001',70000000000000001,'2024-04-09 08:21:17','2024-04-10 20:11:33'),
    ('steam_9800101',70000000000000001,NULL,'2023-08-27 14:40:11');
INSERT INTO UserReleaseTags VALUES
    (70000000000000001,'gog_1900000001','Exploration'),
    (70000000000000001,'gog_1900000001','Weekend'),
    (70000000000000001,'gog_1900000002','Weekend');
INSERT INTO UserReleaseProperties VALUES (70000000000000001,'gog_1900000005',1);
INSERT INTO Platforms VALUES (2,'steam'),(3,'epic');
INSERT INTO InstalledExternalProducts VALUES (5,2,'9800101');
INSERT INTO ProductsToReleaseKeys VALUES (NULL,1900000001,'gog_1900000001'),(5,NULL,'steam_9800101');
INSERT INTO PlayTasks VALUES (1,'generic_51000000000000006',70000000000000001,1);
INSERT INTO WebCacheResourceTypes VALUES (1,'verticalCover'),(2,'background'),(3,'squareIcon');
INSERT INTO WebCache SELECT id, userId, releaseKey FROM LibraryReleases WHERE id <= 8;
INSERT INTO WebCacheResources SELECT id, 1, 'portrait.png' FROM WebCache;
INSERT INTO WebCacheResources SELECT id, 2, 'landscape.png' FROM WebCache;
