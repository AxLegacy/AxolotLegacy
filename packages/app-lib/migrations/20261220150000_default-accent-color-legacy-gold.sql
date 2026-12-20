-- Keep established users' choices; fresh installations have not completed onboarding.
UPDATE settings
SET accent_color = 'gold'
WHERE onboarded = FALSE AND accent_color = 'pink';
