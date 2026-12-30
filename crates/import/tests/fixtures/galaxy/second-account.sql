-- Same PC and product, different account. Its title, rating, history and tags are private to that library.
INSERT INTO LibraryReleases VALUES (20, 70000000000000002, 'gog_1900000001');
INSERT INTO LicensedReleases VALUES (20,1);
INSERT INTO GamePieces VALUES
    ('gog_1900000001',7,70000000000000002,'{"title":"Amber Horizon II"}'),
    ('gog_1900000001',59,70000000000000002,'{"myRating":2}');
INSERT INTO GameTimes VALUES (70000000000000002,'gog_1900000001',7);
INSERT INTO UserReleaseTags VALUES (70000000000000002,'gog_1900000001','Second account');
